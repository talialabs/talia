//! The records of one thread (`readCanonicalProjection`,
//! `ProjectionStore.ts:5373-6750`, without the client's history window).
//!
//! The statements are upstream's, index hints included: the database holds the
//! same indexes, and a long thread is read in bounded time only through them.

use std::collections::HashMap;

use serde::de::DeserializeOwned;
use talia_kernel::{ReadError, RecentRuns, RecordFilter, SettledSubagents};
use talia_model::*;
use talia_store::rusqlite::Connection;

use crate::command_runs::{command_turn_items, completed_floor, dispatch_run_ids, recent_run_ids};
use crate::error::Failure;
use crate::order::{message_ordinals, sort_messages};
use crate::query::Sql;
use crate::support;

const LIVE_RUNS: &str = "('preparing', 'queued', 'starting', 'running', 'waiting')";
const LEAF_KINDS: &str = "('tool_call', 'assistant_message', 'reasoning')";
const ENDED_STATUSES: &str = "('completed', 'interrupted', 'failed', 'cancelled', 'rolled_back')";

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
    support::check(filter)?;
    let thread = thread(conn, thread_id)?.ok_or_else(|| ReadError::NotFound(thread_id.clone()))?;
    let id = thread_id.as_str();
    let wants = |field| fields.contains(&field);

    let recent = match &filter.recent_command_runs {
        Some(keep) => Some(recent_run_ids(conn, id, keep, false)?),
        None => None,
    };
    let dispatch = filter
        .recent_command_runs
        .as_ref()
        .is_some_and(|keep| keep.for_dispatch);
    let selected = match (&recent, &filter.stop_run_ids) {
        (Some(recent), _) if dispatch => Some(dispatch_run_ids(conn, id, recent)?),
        (_, Some(stop_run_ids)) => {
            let keep = RecentRuns {
                keep_run_ids: stop_run_ids.clone(),
                ..RecentRuns::default()
            };
            Some(recent_run_ids(conn, id, &keep, true)?)
        }
        (_, None) => filter.run_ids.as_ref().map(|ids| strings(ids)),
    };
    let read = Read {
        conn,
        id,
        filter,
        recent,
        selected,
    };

    // A read of the whole history loads only what a command looks at.
    let narrows = filter.run_ids.is_some()
        || filter.run_for_message_id.is_some()
        || filter.run_statuses.is_some()
        || filter.turn_item_run_id.is_some()
        || filter.turn_item_run_ids.is_some()
        || filter.turn_item_node_ids.is_some()
        || filter.turn_item_request_ids.is_some()
        || filter.turn_item_statuses.is_some();
    let prompt_runs = read
        .recent
        .as_ref()
        .filter(|_| wants(RecordField::Runs) && !narrows);
    let floor = match &filter.recent_command_runs {
        Some(keep)
            if prompt_runs.is_some() && keep.omit_older_completed_runs && !keep.for_dispatch =>
        {
            completed_floor(conn, id)?
        }
        _ => None,
    };

    let mut records = ThreadRecords::of(thread);
    if wants(RecordField::Runs) {
        records.runs = read.runs(floor.as_ref())?;
    }
    if wants(RecordField::Attempts) {
        records.attempts = read.attempts()?;
    }
    if wants(RecordField::Nodes) {
        records.nodes = read.nodes()?;
    }
    if wants(RecordField::Subagents) {
        records.subagents = read.subagents()?;
    }
    if wants(RecordField::ProviderSessions) {
        records.provider_sessions = read.provider_sessions()?;
    }
    if wants(RecordField::ProviderThreads) {
        records.provider_threads = read.provider_threads()?;
    }
    if wants(RecordField::ProviderTurns) {
        records.provider_turns = read.provider_turns()?;
    }
    if wants(RecordField::RuntimeRequests) {
        records.runtime_requests = read.runtime_requests()?;
    }
    if wants(RecordField::Messages) {
        records.messages = read.messages()?;
    }
    if wants(RecordField::Plans) {
        records.plans = read.of_thread("plans", "ORDER BY plan_id ASC")?;
    }
    if wants(RecordField::CheckpointScopes) {
        records.checkpoint_scopes = read.of_thread(
            "checkpoint_scopes",
            "ORDER BY ordinal_within_parent ASC, scope_id ASC",
        )?;
    }
    if wants(RecordField::Checkpoints) {
        records.checkpoints = read.checkpoints()?;
    }
    if wants(RecordField::ContextHandoffs) {
        records.context_handoffs = read.of_thread("context_handoffs", "ORDER BY rowid ASC")?;
    }
    if wants(RecordField::ContextTransfers) {
        records.context_transfers = read.context_transfers()?;
    }
    if wants(RecordField::TurnItems) {
        records.turn_items = match prompt_runs {
            Some(recent) => command_turn_items(conn, id, &records.runs, recent)?,
            None => read.turn_items()?,
        };
    }

    if records.messages.len() > 1 {
        // The loaded items already order the messages when they hold every
        // item the lookup reads.
        let loads_every_item_of = |kind: &str| {
            prompt_runs.is_none()
                && wants(RecordField::TurnItems)
                && filter.turn_item_request_ids.is_none()
                && filter.turn_item_statuses.is_none()
                && filter.turn_item_run_id.is_none()
                && filter.turn_item_run_ids.is_none()
                && filter.turn_item_node_ids.is_none()
                && filter
                    .turn_item_types
                    .as_ref()
                    .is_none_or(|types| types.contains(&kind))
        };
        let user_only = records
            .messages
            .iter()
            .all(|message| message.role.as_str() == "user");
        let loaded = loads_every_item_of("user_message")
            && (user_only || loads_every_item_of("assistant_message"));
        let ordinals = if loaded {
            HashMap::new()
        } else {
            // A read of every message of a role asks for the whole thread's.
            let every = filter.message_ids.is_none()
                && filter.message_run_ids.is_none()
                && filter
                    .message_roles
                    .as_ref()
                    .is_none_or(|roles| roles.contains(&"user") && roles.contains(&"assistant"));
            let only = (!every).then(|| {
                records
                    .messages
                    .iter()
                    .map(|message| message.id.as_str())
                    .collect::<Vec<_>>()
            });
            message_ordinals(conn, id, only.as_deref())?
        };
        sort_messages(&mut records.messages, &records.turn_items, ordinals);
    }
    Ok(records)
}

fn strings<T: AsRef<str>>(ids: &[T]) -> Vec<String> {
    ids.iter().map(|id| id.as_ref().to_owned()).collect()
}

/// An empty list matches nothing, and SQLite would still read rows for it.
fn empty<T>(list: &Option<Vec<T>>) -> bool {
    matches!(list, Some(list) if list.is_empty())
}

/// The column of an id filter. An id filter reads by primary key: `+` keeps
/// SQLite off the thread index, which walks every row of the thread.
fn thread_column(by_id: bool) -> &'static str {
    if by_id { "+thread_id" } else { "thread_id" }
}

/// A settled task: ended, its completion acknowledged, delivered or disposed,
/// and outside an active run.
fn settled_subagent(row: &str) -> String {
    format!(
        "({row}.status IN ('completed', 'failed', 'cancelled', 'interrupted')
        AND COALESCE({row}.completion_delivery_state, '') IN ('acknowledged', 'delivered', 'disposed')
        AND NOT EXISTS (
          SELECT 1 FROM orchestration_v2_projection_runs AS run
            INDEXED BY orchestration_v2_projection_runs_run_status_idx
          WHERE run.run_id = {row}.run_id
            AND run.status IN ('preparing', 'queued', 'starting', 'running', 'waiting')
        ))"
    )
}

/// The rows of the thread's tasks that are not settled, found in the index
/// that holds every column the check reads.
fn unsettled_subagent_rowids(sql: &mut Sql, thread_id: &str) {
    sql.push(
        "SELECT candidate.rowid
        FROM orchestration_v2_projection_subagents AS candidate
          INDEXED BY orchestration_v2_projection_subagents_settled_idx
        WHERE candidate.thread_id =",
    )
    .bind(thread_id)
    .push(&format!("AND NOT {}", settled_subagent("candidate")));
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

/// One read of one thread.
struct Read<'a> {
    conn: &'a Connection,
    id: &'a str,
    filter: &'a RecordFilter,
    /// What `recentCommandRuns` found.
    recent: Option<Vec<String>>,
    /// The runs the read is narrowed to.
    selected: Option<Vec<String>>,
}

impl Read<'_> {
    /// `table` names a projection table that has a `thread_id` column.
    fn of_thread<T: DeserializeOwned>(&self, table: &str, order: &str) -> Result<Vec<T>, Failure> {
        let mut sql = Sql::new("SELECT payload_json FROM");
        sql.push(&format!(
            "orchestration_v2_projection_{table} WHERE thread_id ="
        ))
        .bind(self.id)
        .push(order);
        sql.payloads(self.conn)
    }

    /// `AND column IN (the recent runs)`, when the read is of recent runs.
    fn in_recent_runs(&self, sql: &mut Sql, column: &str) -> Result<(), Failure> {
        if let Some(recent) = &self.recent {
            sql.push(&format!("AND {column} IN")).each(recent)?;
        }
        Ok(())
    }

    /// Without the hint SQLite reads every row of the thread to find the
    /// recent runs' rows.
    fn recent_run_index(&self, sql: &mut Sql, index: &str) {
        if self.recent.is_some() {
            sql.push(&format!("INDEXED BY orchestration_v2_projection_{index}"));
        }
    }

    fn runs(
        &self,
        floor: Option<&crate::command_runs::CompletedFloor>,
    ) -> Result<Vec<Run>, Failure> {
        let filter = self.filter;
        let statuses = filter.run_statuses.as_ref().map(|statuses| {
            statuses
                .iter()
                .map(|status| status.as_str())
                .collect::<Vec<_>>()
        });
        let latest = filter.include_latest_run;
        let executed = filter.include_latest_executed_run;
        if empty(&self.selected) || (empty(&filter.run_statuses) && !latest && !executed) {
            return Ok(Vec::new());
        }
        let adds_a_run = executed || (statuses.is_some() && latest);
        let by_id = adds_a_run || self.selected.is_some() || filter.run_for_message_id.is_some();
        let mut sql = Sql::new("SELECT payload_json FROM orchestration_v2_projection_runs");
        if filter.delegated_deliveries_only && !by_id {
            sql.push("INDEXED BY orchestration_v2_projection_runs_delegated_delivery_idx");
        }
        sql.push(&format!("WHERE {} =", thread_column(by_id)))
            .bind(self.id);
        if let Some(floor) = floor {
            sql.push("AND (status <> 'completed' OR ordinal >=")
                .integer(u64::try_from(floor.keep_from_ordinal).unwrap_or(0))
                .push("OR completed_at IS NULL OR completed_at >")
                .bind(&floor.completed_at)
                .push("OR json_extract(payload_json, '$.startedAt') >")
                .bind(&floor.started_at)
                .push(
                    "OR json_extract(payload_json, '$.freshContext') IS 1 OR ordinal = 1
                    OR run_id IN",
                )
                .each(self.recent.as_deref().unwrap_or_default())?;
            sql.push(")");
        }
        if let Some(selected) = &self.selected {
            sql.push("AND run_id IN").each(selected)?;
        }
        if filter.delegated_deliveries_only {
            sql.push(
                "AND CASE WHEN json_valid(payload_json)
                THEN json_type(payload_json, '$.delegatedCompletion.delivery') = 'object'
                ELSE 0 END",
            );
        }
        if let Some(message_id) = &filter.run_for_message_id {
            sql.push(
                "AND run_id = (
                  SELECT run_id FROM orchestration_v2_projection_messages
                  WHERE +thread_id =",
            )
            .bind(self.id)
            .push("AND message_id =")
            .bind(message_id.as_str())
            .push("LIMIT 1)");
        }
        match statuses {
            None => {
                sql.push("ORDER BY ordinal ASC");
            }
            // `+ordinal` stops SQLite from walking every run of the thread to
            // skip a sort; a status index reads only the matching runs.
            Some(statuses) if !latest && !executed => {
                sql.push("AND status IN").each(&statuses)?;
                sql.push("ORDER BY +ordinal ASC");
            }
            Some(statuses) => {
                sql.push(
                    "AND run_id IN (
                      SELECT run_id FROM orchestration_v2_projection_runs
                      WHERE thread_id =",
                )
                .bind(self.id)
                .push("AND status IN")
                .each(&statuses)?;
                sql.push(
                    "UNION
                    SELECT run_id FROM (
                      SELECT run_id FROM orchestration_v2_projection_runs
                      WHERE thread_id =",
                )
                .bind(self.id);
                if executed {
                    // The run that ended last (`runRanAfter`).
                    sql.push(
                        "AND status <> 'queued'
                        AND NOT (status = 'cancelled' AND json_extract(payload_json, '$.startedAt') IS NULL)
                        ORDER BY completed_at IS NULL DESC, completed_at DESC, ordinal DESC,
                          run_id DESC",
                    );
                } else {
                    sql.push(
                        "AND (status <> 'cancelled' OR json_extract(payload_json, '$.startedAt') IS NOT NULL)
                        ORDER BY ordinal DESC",
                    );
                }
                sql.push("LIMIT 1)) ORDER BY ordinal ASC");
            }
        }
        sql.payloads(self.conn)
    }

    fn attempts(&self) -> Result<Vec<RunAttempt>, Failure> {
        let filter = self.filter;
        if empty(&filter.attempt_ids) {
            return Ok(Vec::new());
        }
        let by_id = filter.attempt_ids.is_some() || self.recent.is_some();
        let mut sql =
            Sql::new("SELECT payload_json FROM orchestration_v2_projection_run_attempts WHERE");
        sql.push(&format!("{} =", thread_column(by_id)))
            .bind(self.id);
        if let Some(ids) = &filter.attempt_ids {
            sql.push("AND attempt_id IN").each(ids)?;
        }
        if filter.archive_work_only {
            sql.push(
                "AND run_id IN (
                  SELECT run_id FROM orchestration_v2_projection_runs WHERE thread_id =",
            )
            .bind(self.id)
            .push("AND status IN ('queued', 'preparing')) AND status IN ('pending', 'running')");
        }
        if let (Some(_), Some(selected)) = (&filter.stop_run_ids, &self.selected) {
            sql.push("AND run_id IN").each(selected)?;
        }
        self.in_recent_runs(&mut sql, "run_id")?;
        sql.push("ORDER BY run_id ASC, attempt_ordinal ASC");
        sql.payloads(self.conn)
    }

    fn nodes(&self) -> Result<Vec<Node>, Failure> {
        let filter = self.filter;
        if empty(&filter.node_ids) {
            return Ok(Vec::new());
        }
        let mut sql =
            Sql::new("SELECT payload_json FROM orchestration_v2_projection_nodes AS node");
        if filter.archive_work_only {
            // Without the hint SQLite reads every node of the thread to check
            // its status.
            sql.push("INDEXED BY orchestration_v2_projection_nodes_live_idx");
        }
        sql.push("WHERE");
        if filter.omit_settled_leaf_nodes {
            self.kept_nodes(&mut sql)?;
        } else {
            sql.push(&format!(
                "{}node.thread_id =",
                if filter.node_ids.is_some() { "+" } else { "" }
            ))
            .bind(self.id);
            self.in_recent_runs(&mut sql, "node.run_id")?;
        }
        if let Some(ids) = &filter.node_ids {
            sql.push("AND node.node_id IN").each(ids)?;
        }
        if filter.archive_work_only {
            sql.push("AND node.status IN ('pending', 'starting', 'running', 'waiting')");
        }
        if let Some(run_id) = &filter.node_run_id
            && !filter.omit_settled_leaf_nodes
        {
            sql.push("AND node.run_id =").bind(run_id.as_str());
        }
        sql.push("ORDER BY COALESCE(node.started_at, ''), node.node_id ASC");
        sql.payloads(self.conn)
    }

    /// Every node but the finished leaves of finished runs. Seeks the kept
    /// ones: one filter over the thread reads every settled leaf to drop it.
    /// The first predicate must match migration 083's index expression.
    fn kept_nodes(&self, sql: &mut Sql) -> Result<(), Failure> {
        let filter = self.filter;
        let of_node_run = |sql: &mut Sql| {
            if let Some(run_id) = &filter.node_run_id {
                sql.push("AND run_id =").bind(run_id.as_str());
            }
        };
        sql.push("node.rowid IN (SELECT rowid FROM orchestration_v2_projection_nodes");
        self.recent_run_index(sql, "nodes_thread_run_idx");
        sql.push("WHERE thread_id =").bind(self.id);
        of_node_run(sql);
        sql.push(&format!(
            "AND (kind IN {LEAF_KINDS} AND status IN {ENDED_STATUSES} AND run_id IS NOT NULL) = 0"
        ));
        self.in_recent_runs(sql, "run_id")?;
        if filter.omit_settled_subagent_records {
            // A task's node shares its id. Both indexes hold every column read
            // here, so no settled task or node row is fetched.
            sql.push(
                "EXCEPT
                SELECT settled_node.rowid
                FROM orchestration_v2_projection_subagents AS settled
                  INDEXED BY orchestration_v2_projection_subagents_thread_idx
                CROSS JOIN orchestration_v2_projection_nodes AS settled_node
                  ON settled_node.node_id = settled.subagent_id
                WHERE settled.thread_id =",
            )
            .bind(self.id)
            .push("AND settled.rowid NOT IN (");
            unsettled_subagent_rowids(sql, self.id);
            sql.push(")");
        }
        sql.push("UNION ALL SELECT rowid FROM orchestration_v2_projection_nodes WHERE thread_id =")
            .bind(self.id);
        of_node_run(sql);
        sql.push(
            "AND run_id IN (SELECT run_id FROM orchestration_v2_projection_runs WHERE thread_id =",
        )
        .bind(self.id)
        .push(&format!(
            "AND status IN {LIVE_RUNS}) AND kind IN {LEAF_KINDS} AND status IN {ENDED_STATUSES})"
        ));
        Ok(())
    }

    fn subagents(&self) -> Result<Vec<Subagent>, Failure> {
        let filter = self.filter;
        if empty(&filter.subagent_ids)
            || empty(&filter.subagent_run_ids)
            || empty(&filter.subagent_statuses)
            || empty(&filter.subagent_child_thread_ids)
        {
            return Ok(Vec::new());
        }
        let mut sql = Sql::new(
            "SELECT payload_json FROM orchestration_v2_projection_subagents AS subagent WHERE",
        );
        sql.push(&format!(
            "{} =",
            thread_column(
                filter.subagent_ids.is_some() || filter.subagent_child_thread_ids.is_some()
            )
        ))
        .bind(self.id);
        if let Some(statuses) = &filter.subagent_statuses {
            sql.push("AND status IN").each(statuses)?;
        }
        if let Some(ids) = &filter.subagent_ids {
            sql.push("AND subagent_id IN").each(ids)?;
        }
        if let Some(children) = &filter.subagent_child_thread_ids {
            sql.push("AND child_thread_id IN").each(children)?;
        }
        if let Some(result) = &filter.subagent_remote_result {
            sql.push(
                "AND json_valid(payload_json)
                AND json_extract(payload_json, '$.remoteResultRunId') =",
            )
            .bind(result.run_id.as_str())
            .push("AND json_extract(payload_json, '$.remoteChild.environmentId') =")
            .bind(&result.environment_id)
            .push("AND json_extract(payload_json, '$.remoteChild.threadId') =")
            .bind(result.thread_id.as_str())
            .push(match result.shared {
                true => {
                    "AND json_extract(payload_json, '$.completionDelivery.sharedRemoteResult') = 1"
                }
                false => {
                    "AND json_extract(payload_json, '$.completionDelivery.sharedRemoteResult') IS NULL
                    AND completion_delivery_state IS NOT 'disposed'"
                }
            });
        }
        if let Some(run_ids) = &filter.subagent_run_ids {
            sql.push("AND run_id IN").each(run_ids)?;
        }
        match &filter.omit_settled_subagents {
            SettledSubagents::Keep => {}
            SettledSubagents::Omit => {
                sql.push("AND subagent.rowid IN (");
                unsettled_subagent_rowids(&mut sql, self.id);
                sql.push(")");
            }
            SettledSubagents::OmitExcept(except) => {
                sql.push("AND (subagent_id IN").each(except)?;
                sql.push(&format!("OR NOT {})", settled_subagent("subagent")));
            }
        }
        if filter.archive_work_only {
            sql.push("AND origin = 'app_owned'");
        }
        sql.push("ORDER BY COALESCE(started_at, ''), subagent_id ASC");
        sql.payloads(self.conn)
    }

    fn provider_sessions(&self) -> Result<Vec<ProviderSession>, Failure> {
        let mut sql = Sql::new(
            "SELECT sessions.payload_json
            FROM orchestration_v2_projection_provider_sessions AS sessions
            INNER JOIN orchestration_v2_projection_provider_session_bindings AS bindings
              ON bindings.provider_session_id = sessions.provider_session_id
            WHERE bindings.thread_id =",
        );
        sql.bind(self.id)
            .push("ORDER BY sessions.updated_at ASC, sessions.provider_session_id ASC");
        sql.payloads(self.conn)
    }

    /// The provider threads of the thread's own turns, of its nodes and of its
    /// tasks.
    fn provider_threads(&self) -> Result<Vec<ProviderThread>, Failure> {
        let filter = self.filter;
        if empty(&filter.provider_thread_ids) {
            return Ok(Vec::new());
        }
        let mut sql =
            Sql::new("SELECT payload_json FROM orchestration_v2_projection_provider_threads WHERE");
        if filter.omit_settled_subagent_records {
            // A dispatcher's settled tasks' provider threads belong to the
            // child threads; only a session this thread also uses is probed
            // when it detaches. Each branch of the union seeks.
            sql.push(
                "rowid IN (
                  SELECT rowid FROM orchestration_v2_projection_provider_threads
                  WHERE thread_id =",
            )
            .bind(self.id)
            .push(
                "UNION
                SELECT rowid FROM orchestration_v2_projection_provider_threads
                  INDEXED BY orchestration_v2_projection_provider_threads_owner_idx
                WHERE owner_node_id IN (",
            );
            nodes_owning_provider_threads(&mut sql, self.id);
            sql.push(
                ") UNION
                SELECT rowid FROM orchestration_v2_projection_provider_threads
                WHERE provider_thread_id IN (
                  SELECT provider_thread_id FROM orchestration_v2_projection_subagents
                  WHERE rowid IN (",
            );
            unsettled_subagent_rowids(&mut sql, self.id);
            sql.push(
                ") AND provider_thread_id IS NOT NULL)
                UNION
                SELECT rowid FROM orchestration_v2_projection_provider_threads AS shared
                  INDEXED BY orchestration_v2_projection_provider_threads_session_idx
                WHERE provider_session_id IN (
                    SELECT provider_session_id
                    FROM orchestration_v2_projection_provider_session_bindings
                    WHERE thread_id =",
            )
            .bind(self.id)
            .push(
                ")
                  AND EXISTS (
                    SELECT 1 FROM orchestration_v2_projection_subagents AS owner
                    WHERE owner.provider_thread_id = shared.provider_thread_id
                      AND owner.thread_id =",
            )
            .bind(self.id)
            .push("))");
        } else {
            sql.push("(thread_id =")
                .bind(self.id)
                .push("OR owner_node_id IN (");
            nodes_owning_provider_threads(&mut sql, self.id);
            sql.push(
                ") OR provider_thread_id IN (
                  SELECT provider_thread_id FROM orchestration_v2_projection_subagents
                  WHERE thread_id =",
            )
            .bind(self.id)
            .push("AND provider_thread_id IS NOT NULL))");
        }
        if let Some(ids) = &filter.provider_thread_ids {
            sql.push("AND provider_thread_id IN").each(ids)?;
        }
        sql.push("ORDER BY COALESCE(first_run_ordinal, 0), provider_thread_id ASC");
        sql.payloads(self.conn)
    }

    fn provider_turns(&self) -> Result<Vec<ProviderTurn>, Failure> {
        let filter = self.filter;
        if empty(&filter.provider_turn_ids)
            || empty(&filter.provider_turn_attempt_ids)
            || empty(&filter.provider_turn_thread_ids)
        {
            return Ok(Vec::new());
        }
        let threads = filter.provider_turn_thread_ids.as_deref();
        let mut sql =
            Sql::new("SELECT payload_json FROM orchestration_v2_projection_provider_turns");
        if filter.latest_provider_turn_only && threads.is_some_and(|threads| threads.len() == 1) {
            sql.push("INDEXED BY orchestration_v2_projection_provider_turns_thread_ordinal_idx");
        }
        let by_id = filter.provider_turn_ids.is_some()
            || filter.provider_turn_attempt_ids.is_some()
            || self.recent.is_some();
        sql.push(&format!("WHERE {} =", thread_column(by_id)))
            .bind(self.id);
        if let Some(ids) = &filter.provider_turn_ids {
            sql.push("AND provider_turn_id IN").each(ids)?;
        }
        if self.recent.is_some() {
            sql.push(
                "AND run_attempt_id IN (
                  SELECT attempt_id FROM orchestration_v2_projection_run_attempts
                  WHERE +thread_id =",
            )
            .bind(self.id);
            self.in_recent_runs(&mut sql, "run_id")?;
            sql.push(")");
        }
        if let Some(ids) = &filter.provider_turn_attempt_ids {
            sql.push("AND run_attempt_id IN").each(ids)?;
        }
        match threads {
            None => {}
            // Equality, not `IN`, lets the latest-usage index return its first
            // entry.
            Some([only]) => {
                sql.push("AND provider_thread_id =").bind(only.as_str());
            }
            Some(threads) => {
                sql.push("AND provider_thread_id IN").each(threads)?;
            }
        }
        sql.push(if filter.latest_provider_turn_usage_only {
            // The expression of the usage index, to the letter.
            "AND json_extract(payload_json, '$.tokenUsage') IS NOT NULL
            ORDER BY (CASE
              WHEN lower(json_extract(payload_json, '$.tokenUsage.updatedAt')) = 'now' THEN NULL
              ELSE julianday(json_extract(payload_json, '$.tokenUsage.updatedAt'))
            END) DESC, provider_thread_id ASC, ordinal ASC
            LIMIT 1"
        } else if filter.latest_provider_turn_only {
            "ORDER BY ordinal DESC LIMIT 1"
        } else {
            "ORDER BY provider_thread_id ASC, ordinal ASC"
        });
        sql.payloads(self.conn)
    }

    fn runtime_requests(&self) -> Result<Vec<RuntimeRequest>, Failure> {
        let statuses = &self.filter.runtime_request_statuses;
        if empty(statuses) {
            return Ok(Vec::new());
        }
        let mut sql = Sql::new(
            "SELECT payload_json FROM orchestration_v2_projection_runtime_requests
            WHERE thread_id =",
        );
        sql.bind(self.id);
        if let Some(statuses) = statuses {
            sql.push("AND status IN").each(statuses)?;
        }
        sql.push("ORDER BY created_at ASC, runtime_request_id ASC");
        sql.payloads(self.conn)
    }

    fn messages(&self) -> Result<Vec<Message>, Failure> {
        let filter = self.filter;
        if empty(&filter.message_ids)
            || empty(&filter.message_roles)
            || empty(&filter.message_run_ids)
        {
            return Ok(Vec::new());
        }
        let mut sql = Sql::new("SELECT payload_json FROM orchestration_v2_projection_messages");
        if filter.message_run_ids.is_none() {
            self.recent_run_index(&mut sql, "messages_run_idx");
        } else {
            sql.push("INDEXED BY orchestration_v2_projection_messages_run_idx");
        }
        let by_id = self.recent.is_none() && filter.message_ids.is_some();
        sql.push(&format!("WHERE {} =", thread_column(by_id)))
            .bind(self.id);
        self.in_recent_runs(&mut sql, "run_id")?;
        if let Some(ids) = &filter.message_ids {
            sql.push("AND message_id IN").each(ids)?;
        }
        if let Some(roles) = &filter.message_roles {
            sql.push("AND role IN").each(roles)?;
        }
        if let Some(run_ids) = &filter.message_run_ids {
            sql.push("AND run_id IN").each(run_ids)?;
        }
        let Some(limit) = filter.recent_message_limit else {
            sql.push("ORDER BY created_at ASC, message_id ASC");
            return sql.payloads(self.conn);
        };
        sql.push(&format!(
            "ORDER BY created_at DESC, message_id DESC LIMIT {limit}"
        ));
        let mut newest: Vec<Message> = sql.payloads(self.conn)?;
        newest.reverse();
        Ok(newest)
    }

    fn checkpoints(&self) -> Result<Vec<Checkpoint>, Failure> {
        let ids = &self.filter.checkpoint_ids;
        if empty(ids) {
            return Ok(Vec::new());
        }
        let mut sql =
            Sql::new("SELECT payload_json FROM orchestration_v2_projection_checkpoints WHERE");
        sql.push(&format!("{} =", thread_column(ids.is_some())))
            .bind(self.id);
        if let Some(ids) = ids {
            sql.push("AND checkpoint_id IN").each(ids)?;
        }
        sql.push("ORDER BY scope_id ASC, ordinal_within_scope ASC");
        sql.payloads(self.conn)
    }

    fn context_transfers(&self) -> Result<Vec<ContextTransfer>, Failure> {
        let statuses = &self.filter.context_transfer_statuses;
        if empty(statuses) {
            return Ok(Vec::new());
        }
        let mut sql = Sql::new(
            "SELECT payload_json FROM orchestration_v2_projection_context_transfers WHERE",
        );
        match statuses {
            None => {
                sql.push("(source_thread_id =")
                    .bind(self.id)
                    .push("OR target_thread_id =")
                    .bind(self.id)
                    .push(")");
            }
            // Each side seeks its (thread, status) index.
            Some(statuses) => {
                sql.push(
                    "rowid IN (
                      SELECT rowid FROM orchestration_v2_projection_context_transfers
                      WHERE source_thread_id =",
                )
                .bind(self.id)
                .push("AND status IN")
                .each(statuses)?;
                sql.push(
                    "UNION
                    SELECT rowid FROM orchestration_v2_projection_context_transfers
                    WHERE target_thread_id =",
                )
                .bind(self.id)
                .push("AND status IN")
                .each(statuses)?;
                sql.push(")");
            }
        }
        sql.push("ORDER BY rowid ASC");
        sql.payloads(self.conn)
    }

    fn turn_items(&self) -> Result<Vec<TurnItem>, Failure> {
        let filter = self.filter;
        if empty(&filter.turn_item_request_ids)
            || empty(&filter.turn_item_types)
            || empty(&filter.turn_item_statuses)
            || empty(&filter.turn_item_run_ids)
            || empty(&filter.turn_item_node_ids)
        {
            return Ok(Vec::new());
        }
        let mut sql =
            Sql::new("SELECT payload_json FROM orchestration_v2_projection_turn_items WHERE");
        // Matching on the type, status or run index fetches only the matching
        // payloads; sorted, SQLite would walk the thread by ordinal instead.
        let through_rowids = filter.turn_item_types.is_some()
            || filter.turn_item_statuses.is_some()
            || filter.turn_item_run_id.is_some()
            || filter.turn_item_run_ids.is_some();
        if through_rowids {
            sql.push("rowid IN (SELECT rowid FROM orchestration_v2_projection_turn_items WHERE");
        }
        self.turn_item_match(&mut sql)?;
        if through_rowids {
            sql.push(")");
        }
        sql.push("ORDER BY ordinal ASC, turn_item_id ASC");
        sql.payloads(self.conn)
    }

    /// `turnItemMatch` and `turnItemPredicates`.
    fn turn_item_match(&self, sql: &mut Sql) -> Result<(), Failure> {
        let filter = self.filter;
        sql.push(&format!(
            "{} =",
            thread_column(filter.turn_item_node_ids.is_some())
        ))
        .bind(self.id);
        if filter.archive_work_only {
            sql.push(
                "AND (type <> 'command_execution' OR run_id IN (
                  SELECT run_id FROM orchestration_v2_projection_runs WHERE thread_id =",
            )
            .bind(self.id)
            .push("AND status = 'preparing'))");
        }
        if let Some(ids) = &filter.turn_item_request_ids {
            sql.push("AND json_extract(payload_json, '$.requestId') IN")
                .each(ids)?;
        }
        if let Some(types) = &filter.turn_item_types {
            sql.push("AND type IN").each(types)?;
        }
        if let Some(statuses) = &filter.turn_item_statuses {
            sql.push("AND status IN").each(statuses)?;
        }
        if let Some(run_id) = &filter.turn_item_run_id {
            sql.push("AND run_id =").bind(run_id.as_str());
        }
        if let Some(ids) = &filter.turn_item_node_ids {
            sql.push("AND node_id IN").each(ids)?;
        }
        if let Some(run_ids) = &filter.turn_item_run_ids {
            // SQLite seeks no `OR` of `run_id IN (..)` and `run_id IS NULL`,
            // so a mixed list seeks each part on its own.
            let ids = run_ids.iter().flatten().collect::<Vec<_>>();
            if ids.len() == run_ids.len() {
                sql.push("AND run_id IN").each(&ids)?;
            } else if ids.is_empty() {
                sql.push("AND run_id IS NULL");
            } else {
                sql.push(
                    "AND rowid IN (
                      SELECT rowid FROM orchestration_v2_projection_turn_items
                      WHERE thread_id =",
                )
                .bind(self.id)
                .push("AND run_id IN")
                .each(&ids)?;
                sql.push(
                    "UNION ALL
                    SELECT rowid FROM orchestration_v2_projection_turn_items
                    WHERE thread_id =",
                )
                .bind(self.id)
                .push("AND run_id IS NULL)");
            }
        }
        Ok(())
    }
}
