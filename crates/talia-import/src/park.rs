//! Ends in the copy what the other server goes on doing: with both at it, a
//! prompt would be sent twice, a schedule would fire twice, and two agents
//! would work in one folder.
//!
//! First the rows a server acts on by itself. Then `talia-recovery` ends what
//! was running, so that a thread shows it as after a restart. Last the work
//! that recovery leaves for the restarted server to go on with.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2AppThreadRollbackFailure as RollbackFailure,
    OrchestrationV2DelegatedCompletionCohort as Cohort,
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2DelegatedCompletionTaskDelivery as TaskDelivery,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2HandoffRequestStatus as CardStatus, OrchestrationV2RunStatus as RunStatus,
    OrchestrationV2SubagentOrigin as SubagentOrigin,
    OrchestrationV2SubagentStatus as SubagentStatus, OrchestrationV2ThreadHandoff as Handoff,
    OrchestrationV2ThreadHandoffVariant3 as FailedMove,
    OrchestrationV2TurnItemStatus as ItemStatus, lit,
};
use talia_kernel::{Env, EventSink, Reads, RecordFilter, SettingsReader, Write};
use talia_log::Log;
use talia_model::*;
use talia_reads::SqlReads;
use talia_recovery::Recovery;
use talia_rules as rules;
use talia_store::rusqlite::{self, Connection, OptionalExtension as _, params};
use talia_store::{Store, WriteTx};

use crate::error::{Error, Result, park};
use crate::unreadable::{self, Aside, OPEN_RUN, Unreadable};

pub(crate) const STOPPED: &str =
    "Stopped by the import: the server it was imported from goes on with it.";

pub(crate) const ROLLBACK_STOPPED: &str =
    "Stopped by the import. Go back again if you still want to.";

/// Why a move that was under way counts as failed, as the thread then says.
pub(crate) fn move_stopped(label: &str) -> String {
    format!(
        "Stopped by the import. The server this thread was imported from was moving it and may \
         finish that: look on {label} before you go on with it here."
    )
}

/// A thread that moves or moved to another machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedThread {
    pub id: String,
    pub title: String,
    /// The name of that machine.
    pub label: String,
}

/// What was ended, for the report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stopped {
    pub runs: usize,
    pub queued_messages: usize,
    pub unread_messages: usize,
    pub delegated_tasks: usize,
    pub scheduled_tasks: usize,
    pub pull_request_watches: usize,
    pub guest_links: usize,
    /// Of threads that had reached their usage limit, also settled ones: the
    /// server goes on with some of them by itself.
    pub limit_notes: usize,
    pub workflow_runs: usize,
    pub effects: usize,
}

/// What was switched off, by name, and what of it a person has to know to switch
/// it on again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SwitchedOff {
    /// Projects with "Automatically pull".
    pub pulling: Vec<String>,
    /// That switch, for every project.
    pub pulls_by_default: bool,
    /// Scheduled tasks that were on.
    pub tasks: Vec<String>,
    /// Scheduled tasks that others start by an address.
    pub webhooks: Vec<String>,
}

/// The moves to other machines that the threads are in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Moves {
    /// Waiting to move or moving: ended in the copy.
    pub under_way: Vec<MovedThread>,
    /// Moved: they stay so.
    pub done: Vec<MovedThread>,
}

fn moves(conn: &Connection, states: &str) -> Result<Vec<MovedThread>, talia_store::Error> {
    let sql = format!(
        "SELECT thread_id, title, CAST(label AS TEXT) FROM (
           SELECT thread_id, title, CASE WHEN json_valid(payload_json)
             THEN payload_json ->> '$.handoff.state' END AS state,
             CASE WHEN json_valid(payload_json)
             THEN payload_json ->> '$.handoff.label' END AS label
           FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL)
         WHERE state IN ({states}) ORDER BY title, thread_id"
    );
    let mut statement = conn.prepare(&sql)?;
    // Only a report reads them: a damaged name does not stop the import.
    let moves = statement.query_map([], |row| {
        let text = |column| -> rusqlite::Result<String> {
            let bytes = row.get_ref(column)?.as_bytes_or_null()?;
            Ok(String::from_utf8_lossy(bytes.unwrap_or_default()).into_owned())
        };
        Ok(MovedThread {
            id: text(0)?,
            title: text(1)?,
            label: text(2)?,
        })
    })?;
    Ok(moves.collect::<Result<_, _>>()?)
}

/// A project as its row has it.
pub(crate) struct Project {
    pub id: String,
    pub title: String,
    pub pulls: bool,
}

/// The titles of some scheduled tasks.
fn tasks(conn: &Connection, which: &str) -> Result<Vec<String>, talia_store::Error> {
    let sql = format!("SELECT title FROM scheduled_tasks WHERE {which} ORDER BY title, task_id");
    let mut statement = conn.prepare(&sql)?;
    let titles = statement.query_map([], |row| row.get(0))?;
    Ok(titles.collect::<Result<_, _>>()?)
}

fn projects(conn: &Connection) -> Result<Vec<Project>, talia_store::Error> {
    let mut statement = conn.prepare(
        "SELECT project_id, title, auto_pull != 0 FROM projection_projects
         WHERE deleted_at IS NULL ORDER BY title, project_id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(Project {
            id: row.get(0)?,
            title: row.get(1)?,
            pulls: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Rows that let a client or another machine in.
const DROPPED: &[&str] = &[
    "auth_sessions",
    "auth_pairing_links",
    "auth_connect_devices",
    "peer_environment_links",
    // What waits for a server to act on it.
    "pending_settle_scripts",
    "scheduled_task_webhook_pending",
    "scheduled_task_webhook_replay_keys",
    "scheduled_task_webhook_relay_deliveries",
    "workflow_triggers",
    "workflow_hooks",
    "workflow_waits",
    "workflow_signals",
    "workflow_mail",
    "workflow_pool_places",
    // The journal of the workflow engine. The engine makes these two itself,
    // once workflows were turned on.
    "cluster_messages",
    "cluster_replies",
];

fn has_table(conn: &Connection, table: &str) -> Result<bool, talia_store::Error> {
    let found = conn
        .query_row(
            "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1",
            [table],
            |_| Ok(()),
        )
        .optional()?;
    Ok(found.is_some())
}

/// Threads, but for deleted ones, whose rollback was asked for and not done yet.
type Rollbacks = BTreeSet<ThreadId>;

/// What [`stop_rows`] did.
struct Rows {
    stopped: Stopped,
    off: SwitchedOff,
    moves: Moves,
    projects: Vec<Project>,
    rollbacks: Rollbacks,
}

fn stop_rows(tx: &mut WriteTx<'_>, now: &str) -> Result<Rows, talia_store::Error> {
    let mut stopped = Stopped::default();
    let off = SwitchedOff {
        tasks: tasks(tx, "enabled != 0")?,
        webhooks: tasks(tx, "webhook_token IS NOT NULL")?,
        ..SwitchedOff::default()
    };
    let projects = projects(tx)?;
    let moves = Moves {
        under_way: moves(tx, "'pending', 'departing'")?,
        done: moves(tx, "'departed'")?,
    };
    // Recovery passes over deleted threads, and every open run counts as at
    // work, theirs too.
    tx.execute(
        &format!(
            "UPDATE orchestration_v2_projection_runs
             SET status = 'interrupted', completed_at = ?1,
                 payload_json = CASE WHEN json_valid(payload_json)
                   THEN json_set(payload_json, '$.status', 'interrupted', '$.completedAt', ?1)
                   ELSE payload_json END
             WHERE (status = 'queued' OR {OPEN_RUN}) AND thread_id NOT IN (
               SELECT thread_id FROM orchestration_v2_projection_threads
               WHERE deleted_at IS NULL)"
        ),
        [now],
    )?;
    for table in DROPPED {
        if has_table(tx, table)? {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
    }
    let rollbacks = {
        let mut open = tx.prepare(
            "SELECT DISTINCT thread_id FROM orchestration_v2_effect_outbox
             WHERE status IN ('pending', 'running') AND effect_type = 'provider-thread.rollback'
               AND thread_id IN (
                 SELECT thread_id FROM orchestration_v2_projection_threads
                 WHERE deleted_at IS NULL)",
        )?;
        let ids = open.query_map([], |row| row.get::<_, String>(0))?;
        let ids = ids.collect::<Result<Vec<_>, _>>()?;
        ids.into_iter()
            .filter_map(|id| ThreadId::new(id).ok())
            .collect()
    };
    stopped.effects = tx.execute(
        "UPDATE orchestration_v2_effect_outbox
         SET status = 'cancelled', lease_owner = NULL, lease_expires_at = NULL,
             completed_at = ?1, updated_at = ?1, last_error = ?2
         WHERE status IN ('pending', 'running')",
        params![now, STOPPED],
    )?;
    stopped.scheduled_tasks = tx.execute(
        "UPDATE scheduled_tasks SET enabled = 0 WHERE enabled != 0",
        [],
    )?;
    tx.execute(
        "UPDATE scheduled_tasks
         SET next_run_at = NULL, webhook_token = NULL, webhook_secret = NULL,
             pending_outcome_thread_id = NULL, pending_outcome_message_id = NULL,
             last_run_queued = 0,
             last_run_error = CASE last_run_status WHEN 'running' THEN ?1 ELSE last_run_error END,
             last_run_status = CASE last_run_status WHEN 'running' THEN 'failed'
                                                    ELSE last_run_status END",
        [STOPPED],
    )?;
    tx.execute(
        "UPDATE workflow_steps SET status = 'failed', detail = ?2, ended_at = ?1
         WHERE status = 'running'",
        params![now, STOPPED],
    )?;
    // A cancelled run gets its cleanup step from the next server that has the
    // workflow, unless it had one.
    tx.execute(
        "INSERT INTO workflow_steps (run_id, name, kind, status, attempts, started_at, ended_at)
         SELECT run_id, 'onEnd', 'step', 'completed', 1, ?1, ?1 FROM workflow_runs
         WHERE ended_at IS NULL OR status = 'cancelled'
         ON CONFLICT DO UPDATE SET status = 'completed', ended_at = ?1",
        [now],
    )?;
    stopped.workflow_runs = tx.execute(
        "UPDATE workflow_runs
         SET status = 'cancelled', detail = ?2, held = 0, ended_at = ?1, updated_at = ?1,
             engine_pruned_at = ?1
         WHERE ended_at IS NULL",
        params![now, STOPPED],
    )?;
    tx.execute(
        "UPDATE projection_projects SET auto_pull = 0 WHERE auto_pull != 0",
        [],
    )?;
    Ok(Rows {
        stopped,
        off,
        moves,
        projects,
        rollbacks,
    })
}

/// Threads that still hold work after recovery. A deleted thread is started by
/// nothing.
pub(crate) const HOLDING_WORK: &str = "
    SELECT thread_id FROM (
      SELECT thread_id FROM orchestration_v2_projection_threads
      WHERE json_valid(payload_json) AND (
        json_type(payload_json, '$.limitRecovery') = 'object'
        OR payload_json ->> '$.handoff.state' IN ('pending', 'departing')
        OR json_type(payload_json, '$.guestShare') = 'object'
        OR json_type(payload_json, '$.titleRegeneration') = 'object'
        OR EXISTS (
          SELECT 1 FROM json_each(payload_json, '$.pullRequests')
          WHERE json_type(value, '$.watch') = 'object'))
      UNION
      SELECT thread_id FROM orchestration_v2_projection_runs WHERE status = 'queued'
      UNION
      SELECT thread_id FROM orchestration_v2_projection_runs
      WHERE json_valid(payload_json)
        AND json_extract(payload_json, '$.delegatedCompletion.disposition') = 'open'
      UNION
      SELECT thread_id FROM orchestration_v2_projection_subagents
      WHERE origin = 'app_owned'
        AND (status IN ('idle', 'pending', 'running', 'waiting')
             OR completion_delivery_state IN ('pending', 'claimed')))
    WHERE thread_id IN (
      SELECT thread_id FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL)
    ORDER BY thread_id";

/// Recovery alone would send prompts again and plan continuations.
struct NothingContinues(Arc<ServerSettings>);

impl SettingsReader for NothingContinues {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

fn nothing_continues() -> Result<NothingContinues> {
    let schema = talia_schema::schema("ServerSettings");
    let schema = schema.ok_or_else(|| park(Missing("ServerSettings")))?;
    let mut settings = schema.decode(&json!({})).map_err(park)?;
    if let Some(settings) = settings.as_object_mut() {
        let key = "continueThreadsAfterServerUpdate".to_owned();
        settings.insert(key, Value::Bool(false));
    }
    let settings = serde_json::from_value(settings).map_err(park)?;
    Ok(NothingContinues(Arc::new(settings)))
}

#[derive(Debug, thiserror::Error)]
#[error("talia-schema has no schema named {0}")]
struct Missing(&'static str);

/// What the import found and ended.
pub(crate) struct Parked {
    pub stopped: Stopped,
    pub switched_off: SwitchedOff,
    pub projects: Vec<Project>,
    pub moves: Moves,
    /// Threads that could not be ended like the others.
    pub unreadable: Vec<Unreadable>,
}

/// Ends everything. Afterwards a server that starts on the database has nothing
/// to do until somebody asks it to. `read_all`: threads at rest are read too.
pub(crate) async fn stop_all(store: &Store, env: &Env, read_all: bool) -> Result<Parked> {
    // What is deleted here must not stay readable in the file.
    store
        .exclusive(|conn| -> Result<(), talia_store::Error> {
            conn.query_row("PRAGMA secure_delete = ON", [], |_| Ok(()))?;
            Ok(())
        })
        .await?;
    let now = env.now().to_string();
    let rows = store.write(move |tx| stop_rows(tx, &now)).await?;
    let (mut stopped, rollbacks) = (rows.stopped, rows.rollbacks);

    let log = Arc::new(Log::new(store.clone(), env.clone()));
    let reads = Arc::new(SqlReads::new(store.clone()));
    let recovery = Recovery::new(
        env.clone(),
        reads.clone(),
        log.clone(),
        log.clone(),
        Arc::new(nothing_continues()?),
    );
    let mut aside = Aside::new(store, reads.clone(), env, rollbacks.clone());
    loop {
        let before = store.read(unreadable::running).await?;
        let error = match recovery.recover_all().await {
            Ok(summary) => {
                stopped.runs += summary.terminalized_runs;
                break;
            }
            Err(error) => error,
        };
        // It stops at the first thread it cannot read. What it ended until then
        // it does not say, and does not find again.
        let after = store.read(unreadable::running).await?;
        stopped.runs += before.saturating_sub(after);
        let Some(id) = error.thread_id.clone() else {
            return Err(park(error));
        };
        aside.put(&id, park(error), &mut stopped).await?;
    }

    let mut threads: BTreeSet<ThreadId> = rollbacks.clone();
    let holding = store.read(|conn| unreadable::ids(conn, HOLDING_WORK));
    for id in holding.await? {
        threads.insert(ThreadId::new(id).map_err(park)?);
    }
    threads.extend(reads.threads_with_unread_steers().await.map_err(park)?);
    for id in threads {
        if aside.has(&id) {
            continue;
        }
        let was_rolling_back = rollbacks.contains(&id);
        let events = match stop_thread(&*reads, env, &id, was_rolling_back, &mut stopped).await {
            Ok(events) => events,
            Err(error) => {
                aside.put(&id, error, &mut stopped).await?;
                continue;
            }
        };
        if events.is_empty() {
            continue;
        }
        let write = Write {
            events,
            ..Write::default()
        };
        log.write(write).await.map_err(park)?;
    }
    if read_all {
        aside.read_all().await?;
    }
    let unreadable = aside.finish().await?;
    let mut moves = rows.moves;
    // Those that are not in the copy are named as such.
    let in_copy = |moved: &MovedThread| {
        let left_out = |thread: &Unreadable| thread.left_out && thread.id == moved.id;
        !unreadable.iter().any(left_out)
    };
    moves.under_way.retain(in_copy);
    moves.done.retain(in_copy);
    Ok(Parked {
        stopped,
        switched_off: rows.off,
        projects: rows.projects,
        moves,
        unreadable,
    })
}

struct Events<'a> {
    env: &'a Env,
    thread_id: &'a ThreadId,
    now: Timestamp,
    all: Vec<Event>,
}

impl Events<'_> {
    fn push(&mut self, mut draft: EventDraft) {
        // The thread keeps its place in the list.
        draft.cleanup = true;
        self.all.push(draft.with_id(self.env.event_id()));
    }

    fn draft(&self, body: EventBody) -> EventDraft {
        EventDraft::new(self.thread_id.clone(), self.now, body)
    }
}

async fn stop_thread(
    reads: &dyn Reads,
    env: &Env,
    thread_id: &ThreadId,
    was_rolling_back: bool,
    stopped: &mut Stopped,
) -> Result<Vec<Event>, Error> {
    const FIELDS: &[RecordField] = &[
        RecordField::Runs,
        RecordField::Attempts,
        RecordField::Nodes,
        RecordField::Subagents,
        RecordField::TurnItems,
    ];
    let filter = RecordFilter {
        turn_item_types: Some(vec![
            "user_message",
            "notification",
            "subagent",
            "handoff_request",
        ]),
        ..RecordFilter::default()
    };
    let records = reads.thread_records(thread_id, FIELDS, filter).await;
    let records = records.map_err(park)?;
    let mut events = Events {
        env,
        thread_id,
        now: env.now(),
        all: Vec::new(),
    };
    if records.thread.deleted_at.is_some() {
        return Ok(events.all);
    }
    stop_queue(&records, &mut events, stopped);
    stop_unread(&records, &mut events, stopped);
    stop_delegation(&records, &mut events, stopped);
    let moved = stop_move(&records, &mut events);
    stop_offers(
        &records.thread,
        moved,
        was_rolling_back,
        &mut events,
        stopped,
    );
    Ok(events.all)
}

/// A held queue would go on with the next message sent here.
fn stop_queue(records: &ThreadRecords, events: &mut Events<'_>, stopped: &mut Stopped) {
    let queued = { records.runs.iter() }.filter(|run| run.status == RunStatus::Queued);
    for run in queued {
        stopped.queued_messages += 1;
        for draft in rules::queued_run_cancellation_events(records, run, events.now) {
            events.push(draft);
        }
    }
}

/// A message that a turn took and the agent never read is sent again when a
/// server starts.
fn stop_unread(records: &ThreadRecords, events: &mut Events<'_>, stopped: &mut Stopped) {
    for item in { records.turn_items.iter() }.filter(|item| rules::is_unread_steer(item)) {
        let now = events.now;
        let mut item = item.clone();
        let run_id = match &mut item {
            TurnItem::UserMessage(message) => {
                message.status = ItemStatus::Cancelled;
                message.completed_at = Some(now);
                message.updated_at = now;
                message.run_id.clone()
            }
            TurnItem::Notification(notification) => {
                notification.status = ItemStatus::Cancelled;
                notification.completed_at = Some(now);
                notification.updated_at = now;
                notification.run_id.clone()
            }
            _ => continue,
        };
        stopped.unread_messages += 1;
        let mut draft = events.draft(EventBody::TurnItemUpdated(Box::new(item)));
        draft.run_id = run_id;
        events.push(draft);
    }
}

/// Tasks that this thread gave to others, here or on another machine: they are
/// over, and their results wake nobody.
fn stop_delegation(records: &ThreadRecords, events: &mut Events<'_>, stopped: &mut Stopped) {
    let now = events.now;
    let mine = { records.subagents.iter() }.filter(|task| task.origin == SubagentOrigin::AppOwned);
    for task in mine {
        let is_open = matches!(
            task.status,
            SubagentStatus::Idle
                | SubagentStatus::Pending
                | SubagentStatus::Running
                | SubagentStatus::Waiting
        );
        let state = task.completion_delivery.iter().flatten().next();
        let state = state.map(|delivery| delivery.state);
        let is_delivered = matches!(
            state,
            Some(DeliveryState::Acknowledged | DeliveryState::Delivered | DeliveryState::Disposed)
        );
        // An old task without the field is over and was reported long ago.
        if !is_open && (is_delivered || state.is_none()) {
            continue;
        }
        let mut updated = task.clone();
        updated.updated_at = now;
        updated.completion_delivery = Some(Some(TaskDelivery {
            state: DeliveryState::Disposed,
            observed_by_run_id: None,
            shared_remote_result: None,
        }));
        if is_open {
            stopped.delegated_tasks += 1;
            updated.status = SubagentStatus::Cancelled;
            updated.completed_at = Some(now);
        }
        let of_task = |draft: EventDraft| {
            let mut draft = draft
                .node(task.id.clone())
                .instance(task.provider_instance_id.clone());
            draft.run_id.clone_from(&task.run_id);
            draft
        };
        let mut draft = of_task(events.draft(EventBody::SubagentUpdated(Box::new(updated))));
        draft.driver = Some(task.driver.clone());
        events.push(draft);
        if !is_open {
            continue;
        }
        let node = { records.nodes.iter() }.find(|node| node.id == task.id);
        if let Some(node) = node.filter(|node| {
            matches!(
                node.status,
                NodeStatus::Pending | NodeStatus::Running | NodeStatus::Waiting
            )
        }) {
            let mut node = node.clone();
            node.status = NodeStatus::Cancelled;
            node.completed_at = Some(now);
            events.push(of_task(
                events.draft(EventBody::NodeUpdated(Box::new(node))),
            ));
        }
        for item in &records.turn_items {
            let TurnItem::Subagent(item) = item else {
                continue;
            };
            if item.subagent_id != task.id || item.completed_at.is_some() {
                continue;
            }
            let mut item = item.clone();
            item.status = ItemStatus::Cancelled;
            item.completed_at = Some(now);
            item.updated_at = now;
            let body = EventBody::TurnItemUpdated(Box::new(TurnItem::Subagent(item)));
            events.push(of_task(events.draft(body)));
        }
    }
    for run in &records.runs {
        let Some(Some(cohort)) = &run.delegated_completion else {
            continue;
        };
        if cohort.disposition != Disposition::Open {
            continue;
        }
        // As the queue left it, should it have been queued.
        let written = events.all.iter().rev().find_map(|event| match &event.body {
            EventBody::RunUpdated(written) if written.id == run.id => Some((**written).clone()),
            _ => None,
        });
        let mut updated = written.unwrap_or_else(|| run.clone());
        updated.delegated_completion = Some(Some(Cohort {
            disposition: Disposition::Disposed,
            reopened_after_stop: None,
            next_generation: cohort.next_generation,
            delivery: None,
        }));
        let instance = run.provider_instance_id.clone();
        let draft = events.draft(EventBody::RunUpdated(Box::new(updated)));
        events.push(draft.run(run.id.clone()).instance(instance));
    }
}

/// A move to another machine that was still under way. The server the thread
/// comes from goes on with it, and the link it would go over is not here, so it
/// ends as a failed one; nobody is told, which would start a turn. What is
/// returned is the thread's move from now on.
fn stop_move(records: &ThreadRecords, events: &mut Events<'_>) -> Option<FailedMove> {
    let (handoff_id, environment_id, label) = match records.thread.handoff.as_ref()? {
        Some(Handoff::Variant0(it)) => (&it.handoff_id, &it.environment_id, &it.label),
        Some(Handoff::Variant1(it)) => (&it.handoff_id, &it.environment_id, &it.label),
        _ => return None,
    };
    let failed = FailedMove {
        state: lit::Failed,
        handoff_id: handoff_id.clone(),
        environment_id: environment_id.clone(),
        label: label.clone(),
        last_error: move_stopped(label),
    };
    // The request the user accepted says so too.
    for item in &records.turn_items {
        let TurnItem::HandoffRequest(card) = item else {
            continue;
        };
        let accepted = card.accepted_handoff_id.as_ref().and_then(Option::as_ref);
        if card.handoff_status != CardStatus::Accepted
            || accepted != Some(&failed.handoff_id)
            || card.failure.as_ref().is_some_and(Option::is_some)
        {
            continue;
        }
        let mut card = card.clone();
        card.failure = Some(Some(failed.last_error.clone()));
        card.updated_at = events.now;
        let (run_id, node_id) = (card.run_id.clone(), card.node_id.clone());
        let body = EventBody::TurnItemUpdated(Box::new(TurnItem::HandoffRequest(card)));
        let mut draft = events.draft(body);
        let run = { records.runs.iter() }.find(|run| Some(&run.id) == run_id.as_ref());
        if let Some(run) = run {
            draft = draft.instance(run.provider_instance_id.clone());
        }
        draft.run_id = run_id;
        draft.node_id = node_id;
        events.push(draft);
    }
    Some(failed)
}

/// What the thread itself waits for or offers.
fn stop_offers(
    thread: &Thread,
    moved: Option<FailedMove>,
    was_rolling_back: bool,
    events: &mut Events<'_>,
    stopped: &mut Stopped,
) {
    let mut updated = thread.clone();
    if let Some(failed) = moved {
        updated.handoff = Some(Some(Handoff::Variant3(failed)));
    }
    if let Some(Some(_)) = updated.limit_recovery {
        updated.limit_recovery = Some(None);
        stopped.limit_notes += 1;
    }
    if let Some(Some(_)) = updated.title_regeneration {
        updated.title_regeneration = Some(None);
    }
    if let Some(Some(_)) = updated.guest_share {
        updated.guest_share = Some(None);
        stopped.guest_links += 1;
    }
    for link in updated.pull_requests.iter_mut().flatten().flatten() {
        // As after a Stop: the agent is told so with its next turn, and can watch
        // again from there.
        if let Some(mut watch) = link.watch.take().flatten() {
            watch.stopped_at = Some(Some(events.now.to_string()));
            link.ended_watch = Some(Some(watch));
            stopped.pull_request_watches += 1;
        }
    }
    if was_rolling_back
        && let Some(Some(request_id)) = &updated.rollback_request_id
        && let Ok(message) = ROLLBACK_STOPPED.parse()
    {
        updated.rollback_failure = Some(Some(RollbackFailure {
            request_id: request_id.clone(),
            message,
        }));
    }
    if &updated == thread {
        return;
    }
    let instance = updated.provider_instance_id.clone();
    let draft = events.draft(EventBody::ThreadMetadataUpdated(Box::new(updated)));
    events.push(draft.instance(instance));
}
