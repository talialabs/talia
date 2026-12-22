//! Deleting old skipped runs. Upstream: `prune` of `WorkflowEngine.ts`, and
//! `prunable`, `enginePruned` and `pruneSkipped` of `WorkflowStore.ts`.
//!
//! **This is the code of workflows that deletes runs.** Only skipped runs that
//! nothing invoked and that invoked nothing are deleted, past the newest ones of
//! their workflow that the settings keep, and not before an hour after their
//! end. Their keys stay in `workflow_opened_run_receipts`, so the same issue or
//! delivery does not start a run again.
//!
//! Upstream also drops an ended run's engine journal here. talia does that the
//! moment a run ends (`runs.rs`), all but the row that says the run began here,
//! which stays. What is left of upstream's step is its date,
//! `engine_pruned_at`: a skipped run is deleted only once it has one.

use std::time::Duration;

use talia_prims::DateTimeUtc;
use talia_store::rusqlite::{Connection, params};
use talia_store::{Query as _, Result, Store, WriteTx};

use crate::engine::Engine;
use crate::store::One;

/// How long after its end a run is dated `engine_pruned_at`.
const MARK_AFTER: Duration = Duration::from_secs(60 * 60);
/// Runs one sweep dates.
const MARK_BATCH: i64 = 100;
/// Skipped runs one sweep deletes, over all workflows.
const SKIPPED_PRUNE_BATCH: usize = 500;

/// Dates the runs that ended before `before`. Deletes nothing.
fn mark(tx: &WriteTx<'_>, before: &str, at: &str) -> Result<()> {
    // A cleanup that runs keeps its run as it is.
    tx.run(
        "UPDATE workflow_runs SET engine_pruned_at = ?1 WHERE run_id IN (\
           SELECT run_id FROM workflow_runs r \
           WHERE ended_at IS NOT NULL AND ended_at < ?2 AND engine_pruned_at IS NULL \
             AND NOT EXISTS (SELECT 1 FROM workflow_steps s \
                             WHERE s.run_id = r.run_id AND s.status = 'running') \
           ORDER BY ended_at LIMIT ?3)",
        params![at, before, MARK_BATCH],
    )?;
    Ok(())
}

/// The skipped top-level runs of `workflow` older than the newest `kept`, the
/// oldest first.
fn past_kept(conn: &Connection, workflow: &str, kept: u64, limit: usize) -> Result<Vec<String>> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    // Named, or SQLite picks the status index and reads every skipped run's row.
    let older = "SELECT run_id FROM workflow_runs r INDEXED BY workflow_runs_skipped \
         WHERE workflow = ?1 AND status = 'skipped' AND parent_run_id IS NULL \
           AND ended_at IS NOT NULL AND engine_pruned_at IS NOT NULL \
           AND NOT EXISTS (SELECT 1 FROM workflow_runs c WHERE c.parent_run_id = r.run_id)";
    let rows: Vec<One> = if kept == 0 {
        conn.all(
            &format!("{older} ORDER BY started_at, rowid LIMIT ?2"),
            params![workflow, limit],
        )?
    } else {
        // rowid breaks ties: a burst of runs can share one started_at across
        // the boundary.
        conn.all(
            &format!(
                "{older} AND (started_at, rowid) < (\
                   SELECT started_at, rowid FROM workflow_runs INDEXED BY workflow_runs_skipped \
                   WHERE workflow = ?1 AND status = 'skipped' AND parent_run_id IS NULL \
                   ORDER BY started_at DESC, rowid DESC LIMIT 1 OFFSET ?3) \
                 ORDER BY started_at, rowid LIMIT ?2"
            ),
            params![workflow, limit, i64::try_from(kept - 1).unwrap_or(i64::MAX)],
        )?
    };
    Ok(rows.into_iter().map(|row| row.0).collect())
}

/// Deletes those runs with what is theirs, keeping their keys.
fn delete(tx: &WriteTx<'_>, run_ids: &[String]) -> Result<()> {
    for run_id in run_ids {
        tx.run(
            "INSERT INTO workflow_opened_run_receipts (workflow, idempotency_key) \
             SELECT workflow, idempotency_key FROM workflow_runs WHERE run_id = ?1 \
             ON CONFLICT DO NOTHING",
            [run_id],
        )?;
        for table in [
            "workflow_steps",
            "workflow_marks",
            "workflow_run_references",
            "talia_workflow_journal",
            "workflow_runs",
        ] {
            tx.run(&format!("DELETE FROM {table} WHERE run_id = ?1"), [run_id])?;
        }
    }
    Ok(())
}

/// Deletes up to `limit` skipped runs past each workflow's newest `kept`; the
/// id of one of them, so the lists can be told. The runs are looked for outside
/// the writer: only this takes runs away, and an ended run gets no new child.
/// Each workflow is deleted by itself, so one that fails holds no other back.
pub(crate) async fn prune_skipped(
    store: &Store,
    kept: u64,
    limit: usize,
) -> Result<Option<String>> {
    let workflows: Vec<One> = store
        .read(|conn| -> Result<_> {
            Ok(conn.all(
                "SELECT DISTINCT workflow FROM workflow_runs INDEXED BY workflow_runs_skipped \
                 WHERE status = 'skipped' AND parent_run_id IS NULL",
                [],
            )?)
        })
        .await?;
    let mut left = limit;
    let mut last = None;
    for One(workflow) in workflows {
        if left == 0 {
            break;
        }
        let name = workflow.clone();
        let deleted = async {
            let run_ids = store
                .read(move |conn| past_kept(conn, &name, kept, left))
                .await?;
            if run_ids.is_empty() {
                return Ok(run_ids);
            }
            store
                .write(move |tx| -> Result<_> {
                    delete(tx, &run_ids)?;
                    Ok(run_ids)
                })
                .await
        };
        let deleted: Result<Vec<String>> = deleted.await;
        match deleted {
            Ok(run_ids) => {
                left = left.saturating_sub(run_ids.len());
                last = run_ids.into_iter().next_back().or(last);
            }
            Err(error) => {
                tracing::warn!(workflow, %error, "old skipped runs were not deleted");
            }
        }
    }
    Ok(last)
}

impl Engine {
    /// `ServerSettings.workflowSkippedRunsKept`, while the settings say
    /// workflows are on. `None` while they do not: a settings file that cannot
    /// be read turns into the defaults a moment before the engine stops, and
    /// what is deleted does not come back.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn skipped_kept(&self) -> Option<u64> {
        let settings = self.settings.as_ref()?.current();
        settings
            .workflows_enabled
            .then(|| settings.workflow_skipped_runs_kept.get() as u64)
    }

    /// What the sweep does about old runs.
    pub(crate) async fn prune(&self) -> Result<()> {
        let now = self.now();
        let at = now.format_iso();
        let ago = i64::try_from(MARK_AFTER.as_millis()).unwrap_or_default();
        let before = now
            .checked_add_millis(-ago)
            .map(DateTimeUtc::format_iso)
            .unwrap_or_default();
        self.store.write(move |tx| mark(tx, &before, &at)).await?;
        let Some(kept) = self.skipped_kept() else {
            return Ok(());
        };
        if let Some(run_id) = prune_skipped(&self.store, kept, SKIPPED_PRUNE_BATCH).await? {
            // No watcher is no one to tell.
            let _ = self.changes.send(run_id);
        }
        Ok(())
    }
}
