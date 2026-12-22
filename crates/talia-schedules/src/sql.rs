//! The statements that move a task through a run, as upstream writes them.

use talia_store::rusqlite::{Connection, named_params, params};
use talia_store::{FromRow, Query as _};

use crate::error::{Failure, TaskError};
use crate::rows::{TaskRow, Text, Written};

/// The rows that are due, for the scheduler to decode one by one.
pub(crate) fn due(conn: &Connection, now: &str) -> talia_store::Result<Vec<TaskRow>> {
    conn.all(
        "SELECT * FROM scheduled_tasks
         WHERE enabled = 1 AND next_run_at IS NOT NULL
           AND next_run_at <= ? AND last_run_status <> 'running'
         ORDER BY next_run_at ASC, task_id ASC",
        [now],
    )
}

/// Claims the row for a run that starts now (`markRunning`).
pub(crate) fn mark_running(
    conn: &Connection,
    id: &str,
    started: &str,
    delivery_id: Option<&str>,
) -> Result<(), Failure> {
    let marked: Option<Written> = conn.first(
        "UPDATE scheduled_tasks
         SET updated_at = :started,
             last_run_at = :started,
             last_run_webhook_delivery_id = :delivery,
             last_run_status = 'running',
             last_run_error = NULL,
             last_run_queued = 0,
             pending_outcome_thread_id = NULL,
             pending_outcome_message_id = NULL
         WHERE task_id = :id
         RETURNING task_id",
        named_params! { ":id": id, ":started": started, ":delivery": delivery_id },
    )?;
    marked
        .map(|_| ())
        .ok_or_else(|| TaskError::not_found(id).into())
}

/// How a dispatch ended.
pub(crate) struct Completion<'a> {
    pub id: &'a str,
    pub completed_at: &'a str,
    pub next_run_at: Option<&'a str>,
    pub succeeded: bool,
    pub error: Option<&'a str>,
    /// The thread took the message but no turn has yet.
    pub queued: bool,
    pub started: &'a str,
    pub disable: bool,
    /// The thread and message whose turn is still to be followed.
    pub pending: Option<(&'a str, &'a str)>,
}

/// Records the dispatch on the row the run claimed (`markCompleted`). `false`
/// when the row is no longer that run's: the task may have been deleted and
/// made again with the same id.
pub(crate) fn mark_completed(conn: &Connection, run: &Completion<'_>) -> talia_store::Result<bool> {
    let written: Option<Written> = conn.first(
        "UPDATE scheduled_tasks
         SET updated_at = :completed_at,
             enabled = CASE WHEN :disable THEN 0 ELSE enabled END,
             next_run_at = :next_run_at,
             last_run_status = :status,
             last_run_error = :error,
             last_run_queued = :queued,
             pending_outcome_thread_id = :thread_id,
             pending_outcome_message_id = :message_id,
             run_count = run_count + 1
         WHERE task_id = :id
           AND last_run_status = 'running'
           AND last_run_at = :started
         RETURNING task_id",
        named_params! {
            ":id": run.id,
            ":completed_at": run.completed_at,
            ":disable": run.disable,
            ":next_run_at": run.next_run_at,
            ":status": if run.succeeded { "succeeded" } else { "failed" },
            ":error": run.error,
            ":queued": i64::from(run.queued),
            ":thread_id": run.pending.map(|(thread, _)| thread),
            ":message_id": run.pending.map(|(_, message)| message),
            ":started": run.started,
        },
    )?;
    Ok(written.is_some())
}

/// The command ids of a timed run and of a Run now that started then.
pub(crate) fn direct_command_ids(task_id: &str, started_millis: i64) -> [String; 2] {
    ["scheduled", "manual"]
        .map(|trigger| format!("scheduled-task:{task_id}:{started_millis}:{trigger}"))
}

/// The thread a row is bound to once a run that did not finish is given up: a
/// first run's thread that was made before the binding was written.
macro_rules! recovered_thread {
    () => {
        "CASE WHEN last_run_status = 'running' AND thread_id IS NULL
           AND thread_mode != 'new_thread' AND enabled = 1 AND updated_at = last_run_at
         THEN (
           SELECT t.thread_id FROM orchestration_command_receipts r
           JOIN orchestration_v2_projection_threads t ON t.thread_id = r.aggregate_id
           WHERE (r.command_id = 'scheduled-task:' || scheduled_tasks.task_id
               || ':webhook:' || scheduled_tasks.last_run_webhook_delivery_id
             OR (scheduled_tasks.last_run_webhook_delivery_id IS NULL
               AND r.command_id IN (:scheduled_command, :manual_command)))
             AND r.status = 'accepted' AND r.command_type = 'thread.create'
             AND t.project_id = scheduled_tasks.project_id AND t.deleted_at IS NULL
         ) ELSE thread_id END"
    };
}
pub(crate) use recovered_thread;

/// Binds a task to the thread its delivery's first run made, when that run's
/// binding was lost with the reply.
pub(crate) fn bind_recovered(
    conn: &Connection,
    id: &str,
    delivery_id: &str,
) -> talia_store::Result<()> {
    conn.run(
        concat!(
            "UPDATE scheduled_tasks SET thread_id = ",
            recovered_thread!(),
            " WHERE task_id = :id AND thread_id IS NULL
                AND last_run_webhook_delivery_id = :delivery"
        ),
        named_params! {
            ":id": id,
            ":delivery": delivery_id,
            ":scheduled_command": "",
            ":manual_command": "",
        },
    )?;
    Ok(())
}

/// Ends a run that could not record itself: the scheduler passes over a
/// running row for good, and the dispatch may have gone out
/// (`releaseStuckRun`).
pub(crate) fn release(
    conn: &Connection,
    id: &str,
    message: &str,
    command_ids: &[String; 2],
    delivery_id: Option<&str>,
    next_run_at: Option<&str>,
    now: &str,
) -> talia_store::Result<()> {
    conn.run(
        concat!(
            "UPDATE scheduled_tasks
             SET last_run_status = 'failed',
                 last_run_error = :message,
                 thread_id = ",
            recovered_thread!(),
            ",
                 next_run_at = :next_run_at,
                 updated_at = :now,
                 run_count = run_count + CASE WHEN EXISTS (
                   SELECT 1 FROM scheduled_task_webhook_pending
                   WHERE delivery_id = :delivery AND state = 'running'
                 ) THEN 0 ELSE 1 END
             WHERE task_id = :id AND last_run_status = 'running'"
        ),
        named_params! {
            ":id": id,
            ":message": message,
            ":scheduled_command": command_ids[0],
            ":manual_command": command_ids[1],
            ":delivery": delivery_id,
            ":next_run_at": next_run_at,
            ":now": now,
        },
    )?;
    Ok(())
}

/// What `reschedule` saw of the row it moves on.
pub(crate) struct Seen<'a> {
    pub id: &'a str,
    pub next_run_at: Option<&'a str>,
    pub last_run_at: Option<&'a str>,
    pub updated_at: &'a str,
    pub last_run_status: &'a str,
    pub last_run_error: Option<&'a str>,
}

/// Moves a due run that does not start to its next time, unless a run or an
/// edit has moved the row already. `true` when it did.
pub(crate) fn reschedule(
    conn: &Connection,
    seen: &Seen<'_>,
    next_run_at: Option<&str>,
    now: &str,
    run_error: Option<&str>,
) -> talia_store::Result<bool> {
    let moved: Option<Written> = conn.first(
        "UPDATE scheduled_tasks
         SET next_run_at = ?1,
             updated_at = ?2,
             last_run_status = CASE
               WHEN ?3 IS NOT NULL AND last_run_status IS ?4 AND last_run_error IS ?5
               THEN 'failed' ELSE last_run_status END,
             last_run_error = CASE
               WHEN ?3 IS NOT NULL AND last_run_status IS ?4 AND last_run_error IS ?5
               THEN ?3 ELSE last_run_error END
         WHERE task_id = ?6
           AND next_run_at IS ?7
           AND last_run_at IS ?8
           AND updated_at = ?9
         RETURNING task_id",
        params![
            next_run_at,
            now,
            run_error,
            seen.last_run_status,
            seen.last_run_error,
            seen.id,
            seen.next_run_at,
            seen.last_run_at,
            seen.updated_at,
        ],
    )?;
    Ok(moved.is_some())
}

/// Binds a task without a thread to the thread its first run made
/// (`bindThread`).
pub(crate) fn bind_thread(
    conn: &Connection,
    id: &str,
    created_at: &str,
    project_id: &str,
    thread_id: &str,
) -> talia_store::Result<()> {
    conn.run(
        "UPDATE scheduled_tasks SET thread_id = ?
         WHERE task_id = ? AND created_at = ?
           AND project_id = ?
           AND thread_id IS NULL AND thread_mode != 'new_thread'",
        params![thread_id, id, created_at, project_id],
    )?;
    Ok(())
}

/// A message whose turn a run still waits for.
pub(crate) struct Followed<'a> {
    pub id: &'a str,
    pub started: &'a str,
    pub message_id: &'a str,
}

/// What a held queue leaves on a run.
pub(crate) const HELD: &str = "A previous occurrence is held in the thread queue. Resume or remove \
                               it to run this task again.";

impl Followed<'_> {
    /// Whether the row still waits for this message.
    pub(crate) fn current(&self, conn: &Connection) -> talia_store::Result<bool> {
        let row: Option<Written> = conn.first(
            "SELECT 1 FROM scheduled_tasks
             WHERE task_id = ? AND last_run_at = ? AND pending_outcome_message_id = ?",
            params![self.id, self.started, self.message_id],
        )?;
        Ok(row.is_some())
    }

    /// Stops following. `true` when the row changed.
    pub(crate) fn finish(&self, conn: &Connection) -> talia_store::Result<bool> {
        let changed = conn.run(
            "UPDATE scheduled_tasks
             SET pending_outcome_thread_id = NULL, pending_outcome_message_id = NULL
             WHERE task_id = ? AND pending_outcome_message_id = ?",
            params![self.id, self.message_id],
        )?;
        Ok(changed > 0)
    }

    pub(crate) fn mark_queued(&self, conn: &Connection, queued: bool) -> talia_store::Result<bool> {
        let changed = conn.run(
            "UPDATE scheduled_tasks SET last_run_queued = ?1
             WHERE task_id = ?2 AND last_run_at = ?3
               AND pending_outcome_message_id = ?4
               AND last_run_queued != ?1",
            params![i64::from(queued), self.id, self.started, self.message_id],
        )?;
        Ok(changed > 0)
    }

    pub(crate) fn clear_held(&self, conn: &Connection) -> talia_store::Result<bool> {
        let changed = conn.run(
            "UPDATE scheduled_tasks
             SET last_run_status = 'succeeded', last_run_error = NULL
             WHERE task_id = ? AND last_run_at = ?
               AND pending_outcome_message_id = ?
               AND last_run_status = 'failed' AND last_run_error = ?",
            params![self.id, self.started, self.message_id, HELD],
        )?;
        Ok(changed > 0)
    }

    /// Removes a one-time task whose turn completed at or after its time; its
    /// thread stays. A paused task always has no next run, so that alone
    /// proves nothing.
    pub(crate) fn remove_spent(&self, conn: &Connection) -> talia_store::Result<bool> {
        let removed = conn.run(
            "DELETE FROM scheduled_tasks
             WHERE task_id = ? AND last_run_at = ?
               AND pending_outcome_message_id = ?
               AND last_run_status = 'succeeded' AND next_run_at IS NULL
               AND json_extract(schedule_json, '$.type') = 'once'
               AND julianday(last_run_at) >= julianday(json_extract(schedule_json, '$.runAt'))",
            params![self.id, self.started, self.message_id],
        )?;
        Ok(removed > 0)
    }

    /// Records that the turn did not answer the prompt. Clears Queued in the
    /// same write, so no read sees the run as succeeded meanwhile.
    pub(crate) fn fail(&self, conn: &Connection, error: &str) -> talia_store::Result<bool> {
        let changed = conn.run(
            "UPDATE scheduled_tasks
             SET last_run_status = 'failed', last_run_error = ?, last_run_queued = 0
             WHERE task_id = ? AND last_run_at = ?
               AND pending_outcome_message_id = ?
               AND (last_run_status = 'succeeded'
                 OR (last_run_status = 'failed' AND last_run_error = ?))",
            params![error, self.id, self.started, self.message_id, HELD],
        )?;
        Ok(changed > 0)
    }
}

const INTERRUPTED: &str = "Run was interrupted by a server restart.";

/// Which of the commands of a run were accepted.
pub(crate) fn accepted(
    conn: &Connection,
    command_ids: &[String; 2],
) -> talia_store::Result<Vec<String>> {
    let ids: Vec<Text> = conn.all(
        "SELECT command_id FROM orchestration_command_receipts
         WHERE status = 'accepted' AND command_id IN (?, ?)",
        params![command_ids[0], command_ids[1]],
    )?;
    Ok(ids.into_iter().map(|id| id.0).collect())
}

/// Ends the run a restart interrupted. A run that is made again does not count.
pub(crate) fn end_interrupted(
    conn: &Connection,
    id: &str,
    command_ids: &[String; 2],
    next_run_at: Option<&str>,
    now: &str,
    counts: bool,
) -> talia_store::Result<()> {
    conn.run(
        concat!(
            "UPDATE scheduled_tasks
             SET last_run_status = 'failed',
                 last_run_error = :message,
                 thread_id = ",
            recovered_thread!(),
            ",
                 next_run_at = :next_run_at,
                 updated_at = :now,
                 run_count = run_count + CASE WHEN :counts = 0 THEN 0 WHEN EXISTS (
                   SELECT 1 FROM scheduled_task_webhook_pending
                   WHERE task_id IS :id AND state = 'running'
                     AND delivery_id = scheduled_tasks.last_run_webhook_delivery_id
                 ) THEN 0 ELSE 1 END
             WHERE task_id IS :id AND last_run_status = 'running'"
        ),
        named_params! {
            ":id": id,
            ":message": INTERRUPTED,
            ":scheduled_command": command_ids[0],
            ":manual_command": command_ids[1],
            ":next_run_at": next_run_at,
            ":now": now,
            ":counts": counts,
        },
    )?;
    Ok(())
}

/// The same for a row that does not decode: it is not rescheduled.
pub(crate) fn fail_interrupted(conn: &Connection, id: &str, now: &str) -> talia_store::Result<()> {
    conn.run(
        "UPDATE scheduled_tasks
         SET last_run_status = 'failed',
             last_run_error = :message,
             updated_at = :now,
             run_count = run_count + CASE WHEN EXISTS (
               SELECT 1 FROM scheduled_task_webhook_pending
               WHERE task_id IS :id AND state = 'running'
                 AND delivery_id = scheduled_tasks.last_run_webhook_delivery_id
             ) THEN 0 ELSE 1 END
         WHERE task_id IS :id AND last_run_status = 'running'",
        named_params! { ":id": id, ":message": INTERRUPTED, ":now": now },
    )?;
    Ok(())
}

/// A row whose turn was still followed when the server stopped.
pub(crate) struct Pending {
    pub task_id: String,
    pub started: String,
    pub thread_id: String,
    pub message_id: String,
}

impl FromRow for Pending {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            task_id: row.get(0)?,
            started: row.get(1)?,
            thread_id: row.get(2)?,
            message_id: row.get(3)?,
        })
    }
}

/// The runs whose turns are still to be followed.
pub(crate) fn unfinished(conn: &Connection) -> talia_store::Result<Vec<Pending>> {
    conn.all(
        "SELECT task_id, last_run_at, pending_outcome_thread_id, pending_outcome_message_id
         FROM scheduled_tasks
         WHERE pending_outcome_message_id IS NOT NULL AND last_run_at IS NOT NULL
           AND pending_outcome_thread_id IS NOT NULL",
        [],
    )
}

/// Whether the held delivery already ran to its record.
pub(crate) fn delivery_completed(
    conn: &Connection,
    delivery_id: &str,
) -> talia_store::Result<bool> {
    let found: Option<Written> = conn.first(
        "SELECT 1 FROM scheduled_task_webhook_pending
         WHERE delivery_id = ? AND state = 'completed'",
        [delivery_id],
    )?;
    Ok(found.is_some())
}

/// Marks a held delivery as running; `false` when it was not held.
pub(crate) fn hold_running(conn: &Connection, delivery_id: &str) -> talia_store::Result<bool> {
    let found: Option<Written> = conn.first(
        "UPDATE scheduled_task_webhook_pending SET state = 'running'
         WHERE delivery_id = ? RETURNING delivery_id",
        [delivery_id],
    )?;
    Ok(found.is_some())
}

/// Ends a held delivery. `None` when it was not held, `false` when it had
/// already ended, so its run is counted once.
pub(crate) fn hold_ended(
    conn: &Connection,
    delivery_id: &str,
    succeeded: bool,
) -> talia_store::Result<Option<bool>> {
    let held: Option<Written> = conn.first(
        "SELECT 1 FROM scheduled_task_webhook_pending WHERE delivery_id = ?",
        [delivery_id],
    )?;
    if held.is_none() {
        return Ok(None);
    }
    let ended: Option<Written> = conn.first(
        "UPDATE scheduled_task_webhook_pending SET state = ?2
         WHERE delivery_id = ?1 AND state NOT IN ('completed', 'failed') RETURNING delivery_id",
        params![delivery_id, if succeeded { "completed" } else { "failed" }],
    )?;
    Ok(Some(ended.is_some()))
}

/// The thread that took the command, when it was accepted after all.
pub(crate) fn accepted_thread(
    conn: &Connection,
    command_id: &str,
) -> talia_store::Result<Option<String>> {
    let found: Option<Text> = conn.first(
        "SELECT aggregate_id FROM orchestration_command_receipts
         WHERE command_id = ? AND status = 'accepted'",
        [command_id],
    )?;
    Ok(found.map(|text| text.0))
}
