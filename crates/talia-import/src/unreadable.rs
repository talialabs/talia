//! Threads with a record that cannot be read. Recovery ends the work of a thread
//! from its records, so those that were at work get their rest from their rows:
//! every status, in its column and in the record where that is JSON.
//! If something of such a thread could still start, it is deleted in the copy,
//! and so is every thread that the list cannot show, at work or not: one of them
//! and the list has none at all.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use talia_kernel::{Env, Reads, RecordFilter};
use talia_model::*;
use talia_reads::SqlReads;
use talia_shell::ShellReader;
use talia_store::rusqlite::{Connection, OptionalExtension as _, params};
use talia_store::{Store, WriteTx};

use crate::error::{Error, Result, park};
use crate::park::{HOLDING_WORK, ROLLBACK_STOPPED, STOPPED, Stopped, move_stopped};

/// A thread that is not as in the other app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unreadable {
    pub id: String,
    pub title: String,
    /// Which of its records cannot be read.
    pub records: String,
    /// It is not in the copy.
    pub left_out: bool,
}

/// What each kind of record is to a person.
const RECORDS: &[(RecordField, &str)] = &[
    (RecordField::Runs, "turns"),
    (RecordField::Attempts, "attempts at a turn"),
    (RecordField::Nodes, "steps"),
    (RecordField::Subagents, "subagents"),
    (RecordField::ProviderSessions, "agent processes"),
    (RecordField::ProviderThreads, "agent sessions"),
    (RecordField::ProviderTurns, "turns of the agent"),
    (RecordField::RuntimeRequests, "questions and approvals"),
    (RecordField::Messages, "messages"),
    (RecordField::Plans, "plans"),
    (RecordField::TurnItems, "timeline entries"),
    (RecordField::CheckpointScopes, "checkpoints"),
    (RecordField::Checkpoints, "checkpoints"),
    (RecordField::ContextHandoffs, "handoffs"),
    (RecordField::ContextTransfers, "forks and handoffs"),
];

/// Names the kinds of records of a thread that cannot be read; `None` if all
/// can. What is in them is not for a report, and an error may quote it.
async fn unreadable_records(reads: &SqlReads, id: &ThreadId) -> Option<String> {
    let thread = reads.thread_records(id, &[], RecordFilter::default()).await;
    if thread.is_err() {
        return Some("its own record".to_owned());
    }
    let mut kinds: Vec<&str> = Vec::new();
    for (field, name) in RECORDS {
        let fields = [*field];
        let read = reads.thread_records(id, &fields, RecordFilter::default());
        if read.await.is_err() && !kinds.contains(name) {
            kinds.push(name);
        }
    }
    if !kinds.is_empty() {
        return Some(format!("one of its {}", kinds.join(", one of its ")));
    }
    // What another thread has in common with it.
    let shared = reads.recovery_records(id).await;
    shared
        .is_err()
        .then(|| "an agent session or process it was using".to_owned())
}

pub(crate) struct Aside<'a> {
    store: &'a Store,
    reads: Arc<SqlReads>,
    list: ShellReader,
    env: &'a Env,
    /// Threads with a rollback that was not done yet.
    rollbacks: BTreeSet<ThreadId>,
    threads: BTreeMap<ThreadId, Unreadable>,
}

impl<'a> Aside<'a> {
    pub fn new(
        store: &'a Store,
        reads: Arc<SqlReads>,
        env: &'a Env,
        rollbacks: BTreeSet<ThreadId>,
    ) -> Self {
        Self {
            store,
            reads,
            list: ShellReader::new(store.clone(), None, env.clock.clone()),
            env,
            rollbacks,
            threads: BTreeMap::new(),
        }
    }

    pub fn has(&self, id: &ThreadId) -> bool {
        self.threads.contains_key(id)
    }

    /// Takes a thread out of the work of the import, which failed on it with
    /// `error`. That is returned if the thread is not to blame.
    pub async fn put(&mut self, id: &ThreadId, error: Error, stopped: &mut Stopped) -> Result<()> {
        if let Some(thread) = self.threads.get_mut(id) {
            if thread.left_out {
                return Err(error);
            }
            thread.left_out = true;
            return self.delete(id).await;
        }
        let Some(records) = unreadable_records(&self.reads, id).await else {
            return Err(error);
        };
        tracing::warn!(thread_id = %id, %records, "a thread at work has a record that cannot be read");
        let (thread_id, now) = (id.to_string(), self.env.now().to_string());
        let title = self.title(id).await?;
        let was_rolling_back = self.rollbacks.contains(id);
        let rest = self.store.write({
            let id = thread_id.clone();
            move |tx| rest(tx, &id, &now, was_rolling_back)
        });
        let left_out = match rest.await {
            Ok(ended) => {
                stopped.runs += ended.runs;
                stopped.queued_messages += ended.queued_messages;
                stopped.delegated_tasks += ended.delegated_tasks;
                stopped.pull_request_watches += ended.pull_request_watches;
                stopped.guest_links += ended.guest_links;
                stopped.limit_notes += ended.limit_notes;
                false
            }
            // A record can be so broken that its row cannot be changed.
            Err(error) => {
                tracing::warn!(thread_id = %id, %error, "its rows cannot be put to rest");
                self.delete(id).await?;
                true
            }
        };
        let thread = Unreadable {
            id: thread_id,
            title,
            records,
            left_out,
        };
        self.threads.insert(id.clone(), thread);
        Ok(())
    }

    /// Reads every thread and names those with a record that cannot be read: a
    /// newer app may write what talia does not know, also in what has ended.
    pub async fn read_all(&mut self) -> Result<()> {
        for id in self.store.read(|conn| ids(conn, SHOWN)).await? {
            let id = ThreadId::new(id).map_err(park)?;
            if self.has(&id) {
                continue;
            }
            if let Some(records) = unreadable_records(&self.reads, &id).await {
                tracing::warn!(thread_id = %id, %records, "a thread has a record that cannot be read");
                let thread = Unreadable {
                    title: self.title(&id).await?,
                    id: id.to_string(),
                    records,
                    left_out: false,
                };
                self.threads.insert(id, thread);
            }
        }
        Ok(())
    }

    /// Leaves out what is not at rest, and what the thread list cannot show.
    pub async fn finish(mut self) -> Result<Vec<Unreadable>> {
        let mut at_work = self.reads.threads_to_recover().await.map_err(park)?;
        at_work.extend(
            self.reads
                .threads_with_unread_steers()
                .await
                .map_err(park)?,
        );
        let holding = self.store.read(|conn| ids(conn, HOLDING_WORK)).await?;
        let resting: Vec<ThreadId> = { self.threads.iter() }
            .filter(|(_, thread)| !thread.left_out)
            .map(|(id, _)| id.clone())
            .collect();
        for id in resting {
            let at_rest = !at_work.contains(&id) && !holding.iter().any(|held| held == id.as_str());
            if at_rest && matches!(self.list.thread_shell(id.as_str()).await, Ok(Some(_))) {
                continue;
            }
            self.leave_out(id).await?;
        }
        if self.list.thread_snapshot().await.is_err() {
            for id in self.store.read(|conn| ids(conn, SHOWN)).await? {
                if self.list.thread_shell(&id).await.is_err() {
                    self.leave_out(ThreadId::new(id).map_err(park)?).await?;
                }
            }
            // No thread is to blame for what is left.
            self.list.thread_snapshot().await.map_err(park)?;
        }
        Ok(self.threads.into_values().collect())
    }

    async fn leave_out(&mut self, id: ThreadId) -> Result<()> {
        self.delete(&id).await?;
        if let Some(thread) = self.threads.get_mut(&id) {
            thread.left_out = true;
            return Ok(());
        }
        let records = unreadable_records(&self.reads, &id).await;
        let records = records.unwrap_or_else(|| "what the thread list shows of it".to_owned());
        tracing::warn!(thread_id = %id, %records, "the thread list cannot show a thread");
        let thread = Unreadable {
            title: self.title(&id).await?,
            id: id.to_string(),
            records,
            left_out: true,
        };
        self.threads.insert(id, thread);
        Ok(())
    }

    async fn title(&self, id: &ThreadId) -> Result<String> {
        let id = id.to_string();
        let title = self.store.read(move |conn| title(conn, &id));
        Ok(title.await?.unwrap_or_default())
    }

    async fn delete(&self, id: &ThreadId) -> Result<()> {
        let (id, now) = (id.to_string(), self.env.now().to_string());
        let deleted = self.store.write(move |tx| delete(tx, &id, &now));
        Ok(deleted.await?)
    }
}

pub(crate) fn ids(conn: &Connection, sql: &str) -> Result<Vec<String>, talia_store::Error> {
    let mut statement = conn.prepare(sql)?;
    let ids = statement.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// The threads that the list has.
const SHOWN: &str = "SELECT thread_id FROM orchestration_v2_projection_threads
    WHERE deleted_at IS NULL ORDER BY thread_id";

fn title(conn: &Connection, id: &str) -> Result<Option<String>, talia_store::Error> {
    let sql = "SELECT title FROM orchestration_v2_projection_threads WHERE thread_id = ?1";
    let title = conn.query_row(sql, [id], |row| row.get(0));
    Ok(title.optional()?)
}

/// Its open runs end with it: recovery skips a deleted thread, and what keeps
/// the machine awake or an agent from its update counts every run. Not as
/// cancelled: of those an index reads the record, which may be no JSON.
fn delete(tx: &mut WriteTx<'_>, id: &str, now: &str) -> Result<(), talia_store::Error> {
    tx.execute(
        &format!(
            "UPDATE orchestration_v2_projection_runs
             SET status = 'interrupted', completed_at = ?2,
                 payload_json = CASE WHEN json_valid(payload_json)
                   THEN json_set(payload_json, '$.status', 'interrupted', '$.completedAt', ?2)
                   ELSE payload_json END
             WHERE thread_id = ?1 AND (status = 'queued' OR {OPEN_RUN})"
        ),
        params![id, now],
    )?;
    tx.execute(
        "UPDATE orchestration_v2_projection_threads
         SET deleted_at = ?2,
             payload_json = CASE WHEN json_valid(payload_json)
               THEN json_set(payload_json, '$.deletedAt', ?2) ELSE payload_json END
         WHERE thread_id = ?1",
        params![id, now],
    )?;
    Ok(())
}

/// The runs still open, but for the queued ones.
pub(crate) const OPEN_RUN: &str = "status IN ('preparing', 'starting', 'running', 'waiting')";
const OPEN: &str = "status IN ('pending', 'starting', 'running', 'waiting')";

/// How many turns are running, of all threads.
pub(crate) fn running(conn: &Connection) -> Result<usize, talia_store::Error> {
    let sql = format!("SELECT COUNT(*) FROM orchestration_v2_projection_runs WHERE {OPEN_RUN}");
    let count: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
    Ok(usize::try_from(count).unwrap_or_default())
}

/// Puts a thread to rest by its rows: `?1` is the thread, `?2` the time.
fn rest(
    tx: &mut WriteTx<'_>,
    id: &str,
    now: &str,
    was_rolling_back: bool,
) -> Result<Stopped, talia_store::Error> {
    // `columns` and `record` are what changes in the row and in its JSON.
    let end = |table: &str, which: &str, columns: &str, record: &str| {
        let sql = format!(
            "UPDATE orchestration_v2_projection_{table}
             SET {columns}, payload_json = CASE WHEN json_valid(payload_json)
               THEN {record} ELSE payload_json END
             WHERE {which}"
        );
        // Every statement names both, so that all take the same two values.
        tx.execute(&format!("{sql} AND ?1 = ?1 AND ?2 = ?2"), params![id, now])
    };
    let of_thread = |which: &str| format!("thread_id = ?1 AND {which}");
    let cancelled = "json_set(payload_json, '$.status', 'cancelled', '$.completedAt', ?2)";
    let changed = "json_set(payload_json, '$.status', 'cancelled', '$.completedAt', ?2,
        '$.updatedAt', ?2)";

    let mut stopped = Stopped::default();
    let ended = "status = 'cancelled', completed_at = ?2";
    stopped.runs = end("runs", &of_thread(OPEN_RUN), ended, cancelled)?;
    stopped.queued_messages = end("runs", &of_thread("status = 'queued'"), ended, cancelled)?;
    end(
        "runs",
        &of_thread(
            "CASE WHEN json_valid(payload_json)
               THEN json_type(payload_json, '$.delegatedCompletion') = 'object' ELSE 0 END",
        ),
        "status = status",
        "json_set(payload_json, '$.delegatedCompletion.disposition', 'disposed',
                  '$.delegatedCompletion.delivery', NULL)",
    )?;
    let status = "status = 'cancelled'";
    end("run_attempts", &of_thread(OPEN), status, cancelled)?;
    end("nodes", &of_thread(OPEN), ended, cancelled)?;
    end("provider_turns", &of_thread(OPEN), ended, cancelled)?;
    let task = "status = 'cancelled', completed_at = ?2, updated_at = ?2";
    let open_task = "status IN ('idle', 'pending', 'starting', 'running', 'waiting')";
    let mine = format!("{open_task} AND origin = 'app_owned'");
    stopped.delegated_tasks = end("subagents", &of_thread(&mine), task, changed)?;
    end("subagents", &of_thread(open_task), task, changed)?;
    end(
        "subagents",
        &of_thread("completion_delivery_state IN ('pending', 'claimed')"),
        "completion_delivery_state = 'disposed'",
        r#"json_set(payload_json, '$.completionDelivery', json('{"state":"disposed"}'))"#,
    )?;
    let item = "status = 'cancelled', updated_at = ?2";
    let secret = "CASE WHEN json_extract(payload_json, '$.secretStatus') = 'pending'
        THEN json_set(payload_json, '$.secretStatus', 'cancelled') ELSE payload_json END";
    let item_record = format!(
        "json_replace(json_set({secret}, '$.status', 'cancelled', '$.completedAt', ?2,
            '$.updatedAt', ?2), '$.streaming', json('false'))"
    );
    end("turn_items", &of_thread(OPEN), item, &item_record)?;
    end(
        "messages",
        &of_thread("streaming != 0"),
        "streaming = 0",
        "json_set(payload_json, '$.streaming', json('false'))",
    )?;
    end(
        "runtime_requests",
        &of_thread("status = 'pending'"),
        "status = 'expired', resolved_at = ?2",
        &format!(
            "json_set(payload_json, '$.status', 'expired', '$.resolvedAt', ?2,
               '$.responseCapability', json_object('type', 'not_resumable', 'reason', '{STOPPED}'))"
        ),
    )?;
    // Also those that a native subagent of the thread has.
    let agent_threads = "provider_thread_id IN (
          SELECT provider_thread_id FROM orchestration_v2_projection_provider_threads
          WHERE thread_id = ?1
          UNION
          SELECT provider_thread_id FROM orchestration_v2_projection_provider_threads
          WHERE owner_node_id IN (
            SELECT node_id FROM orchestration_v2_projection_nodes WHERE thread_id = ?1)
          UNION
          SELECT provider_thread_id FROM orchestration_v2_projection_subagents
          WHERE thread_id = ?1 AND origin = 'provider_native')";
    end(
        "provider_threads",
        &format!(
            "{agent_threads} AND (status = 'active' OR CASE WHEN json_valid(payload_json)
               THEN json_array_length(payload_json, '$.pendingBackgroundTasks') > 0 ELSE 0 END)"
        ),
        "status = CASE status WHEN 'active' THEN 'idle' ELSE status END, updated_at = ?2",
        "json_set(payload_json, '$.updatedAt', ?2, '$.pendingBackgroundTasks', json('[]'),
           '$.status', CASE status WHEN 'active' THEN 'idle' ELSE status END)",
    )?;
    end(
        "provider_sessions",
        "(thread_id = ?1 OR provider_session_id IN (
            SELECT provider_session_id FROM orchestration_v2_projection_provider_session_bindings
            WHERE thread_id = ?1))
         AND status != 'stopped'",
        "status = CASE status WHEN 'error' THEN status ELSE 'stopped' END, updated_at = ?2",
        "json_set(payload_json, '$.updatedAt', ?2, '$.extensionStatuses', json('[]'),
           '$.status', CASE status WHEN 'error' THEN status ELSE 'stopped' END)",
    )?;

    // What the thread itself waits for or offers.
    let has = |key: &str| {
        of_thread(&format!(
            "CASE WHEN json_valid(payload_json)
               THEN json_type(payload_json, '$.{key}') = 'object' ELSE 0 END"
        ))
    };
    for key in ["limitRecovery", "titleRegeneration", "guestShare"] {
        let record = format!("json_set(payload_json, '$.{key}', NULL)");
        let count = end("threads", &has(key), "title = title", &record)?;
        match key {
            "guestShare" => stopped.guest_links = count,
            "limitRecovery" => stopped.limit_notes = count,
            _ => {}
        }
    }
    stop_move(tx, id)?;
    if was_rolling_back {
        tx.execute(
            "UPDATE orchestration_v2_projection_threads
             SET payload_json = json_set(payload_json, '$.rollbackFailure', json_object(
               'requestId', payload_json ->> '$.rollbackRequestId', 'message', ?2))
             WHERE thread_id = ?1 AND CASE WHEN json_valid(payload_json)
               THEN json_type(payload_json, '$.rollbackRequestId') = 'text' ELSE 0 END",
            params![id, ROLLBACK_STOPPED],
        )?;
    }
    for link in watched(tx, id)? {
        // As after a Stop.
        stopped.pull_request_watches += tx.execute(
            &format!(
                "UPDATE orchestration_v2_projection_threads
                 SET payload_json = json_remove(json_set(payload_json,
                   '$.pullRequests[{link}].endedWatch',
                   json_set(payload_json -> '$.pullRequests[{link}].watch', '$.stoppedAt', ?2)),
                   '$.pullRequests[{link}].watch')
                 WHERE thread_id = ?1"
            ),
            params![id, now],
        )?;
    }
    Ok(stopped)
}

/// A move still under way ends as a failed one, as `park` ends it.
fn stop_move(tx: &mut WriteTx<'_>, id: &str) -> Result<(), talia_store::Error> {
    let under_way = tx
        .query_row(
            "SELECT handoff ->> '$.handoffId', handoff ->> '$.label' FROM (
               SELECT CASE WHEN json_valid(payload_json)
                 THEN payload_json -> '$.handoff' END AS handoff
               FROM orchestration_v2_projection_threads WHERE thread_id = ?1)
             WHERE handoff ->> '$.state' IN ('pending', 'departing')",
            [id],
            |row| {
                let text = |column| row.get::<_, Option<String>>(column);
                Ok((text(0)?, text(1)?))
            },
        )
        .optional()?;
    let Some((handoff_id, label)) = under_way else {
        return Ok(());
    };
    let why = move_stopped(&label.unwrap_or_default());
    tx.execute(
        "UPDATE orchestration_v2_projection_turn_items
         SET payload_json = json_set(payload_json, '$.failure', ?3)
         WHERE thread_id = ?1 AND CASE WHEN json_valid(payload_json)
           THEN payload_json ->> '$.type' = 'handoff_request'
             AND payload_json ->> '$.handoffStatus' = 'accepted'
             AND payload_json ->> '$.acceptedHandoffId' = ?2
             AND payload_json ->> '$.failure' IS NULL ELSE 0 END",
        params![id, handoff_id, why],
    )?;
    tx.execute(
        "UPDATE orchestration_v2_projection_threads
         SET payload_json = json_set(payload_json, '$.handoff', json_object(
           'state', 'failed',
           'handoffId', payload_json ->> '$.handoff.handoffId',
           'environmentId', payload_json ->> '$.handoff.environmentId',
           'label', payload_json ->> '$.handoff.label',
           'lastError', ?2))
         WHERE thread_id = ?1",
        params![id, why],
    )?;
    Ok(())
}

/// The places of the pull requests that the thread watches.
fn watched(conn: &Connection, id: &str) -> Result<Vec<i64>, talia_store::Error> {
    let mut statement = conn.prepare(
        "SELECT link.key FROM orchestration_v2_projection_threads AS thread,
           json_each(CASE WHEN json_valid(thread.payload_json) THEN thread.payload_json
                     ELSE '{}' END, '$.pullRequests') AS link
         WHERE thread.thread_id = ?1 AND json_type(link.value, '$.watch') = 'object'",
    )?;
    let places = statement.query_map([id], |row| row.get(0))?;
    Ok(places.collect::<Result<_, _>>()?)
}

#[cfg(test)]
#[path = "unreadable_tests.rs"]
mod tests;
