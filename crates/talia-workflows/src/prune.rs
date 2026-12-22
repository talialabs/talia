//! Deleting what old runs no longer need. Upstream: `prune` of
//! `WorkflowEngine.ts`, and `prunable`, `enginePruned` and `pruneSkipped` of
//! `WorkflowStore.ts`.
//!
//! **This is the code of workflows that deletes runs.** Only skipped runs that
//! nothing invoked and that invoked nothing are deleted, past the newest ones of
//! their workflow that the settings keep, and not before an hour after their
//! end. Their keys stay in `workflow_opened_run_receipts`, so the same issue or
//! delivery does not start a run again.

use std::time::Duration;

use talia_prims::DateTimeUtc;
use talia_store::rusqlite::params;
use talia_store::{Query as _, Result, WriteTx};

use crate::engine::Engine;
use crate::store::One;

/// How long after its end a run's journal stays.
const PRUNE_AFTER: Duration = Duration::from_secs(60 * 60);
/// Runs whose journal one sweep drops.
const PRUNE_BATCH: i64 = 100;
/// Skipped runs one sweep deletes.
const SKIPPED_PRUNE_BATCH: i64 = 500;
/// `DEFAULT_WORKFLOW_SKIPPED_RUNS_KEPT`, for when the settings cannot be read.
const SKIPPED_KEPT: u64 = 500;

/// Marks the runs that ended before `before` as done with their journals.
fn journals(tx: &WriteTx<'_>, before: &str, at: &str) -> Result<()> {
    // A cleanup that runs keeps its run as it is.
    tx.run(
        "UPDATE workflow_runs SET engine_pruned_at = ?1 WHERE run_id IN (\
           SELECT run_id FROM workflow_runs r \
           WHERE ended_at IS NOT NULL AND ended_at < ?2 AND engine_pruned_at IS NULL \
             AND NOT EXISTS (SELECT 1 FROM workflow_steps s \
                             WHERE s.run_id = r.run_id AND s.status = 'running') \
           ORDER BY ended_at LIMIT ?3)",
        params![at, before, PRUNE_BATCH],
    )?;
    Ok(())
}

/// The skipped top-level runs of `workflow` older than the newest `kept`, the
/// oldest first.
fn past_kept(tx: &WriteTx<'_>, workflow: &str, kept: u64, limit: i64) -> Result<Vec<String>> {
    // Named, or SQLite picks the status index and reads every skipped run's row.
    let older = "SELECT run_id FROM workflow_runs r INDEXED BY workflow_runs_skipped \
         WHERE workflow = ?1 AND status = 'skipped' AND parent_run_id IS NULL \
           AND ended_at IS NOT NULL AND engine_pruned_at IS NOT NULL \
           AND NOT EXISTS (SELECT 1 FROM workflow_runs c WHERE c.parent_run_id = r.run_id)";
    let rows: Vec<One> = if kept == 0 {
        tx.all(
            &format!("{older} ORDER BY started_at, rowid LIMIT ?2"),
            params![workflow, limit],
        )?
    } else {
        // rowid breaks ties: a burst of runs can share one started_at across
        // the boundary.
        tx.all(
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

/// Deletes up to `limit` skipped runs past each workflow's newest `kept`, with
/// their steps; the id of one of them, so the lists can be told.
fn skipped(tx: &WriteTx<'_>, kept: u64, limit: i64) -> Result<Option<String>> {
    let workflows: Vec<One> = tx.all(
        "SELECT DISTINCT workflow FROM workflow_runs INDEXED BY workflow_runs_skipped \
         WHERE status = 'skipped' AND parent_run_id IS NULL",
        [],
    )?;
    let mut left = limit;
    let mut last = None;
    for One(workflow) in workflows {
        if left <= 0 {
            break;
        }
        for run_id in past_kept(tx, &workflow, kept, left)? {
            tx.run(
                "INSERT INTO workflow_opened_run_receipts (workflow, idempotency_key) \
                 SELECT workflow, idempotency_key FROM workflow_runs WHERE run_id = ?1 \
                 ON CONFLICT DO NOTHING",
                [&run_id],
            )?;
            for table in [
                "workflow_steps",
                "workflow_marks",
                "workflow_run_references",
                "talia_workflow_journal",
                "workflow_runs",
            ] {
                tx.run(&format!("DELETE FROM {table} WHERE run_id = ?1"), [&run_id])?;
            }
            left -= 1;
            last = Some(run_id);
        }
    }
    Ok(last)
}

impl Engine {
    /// `ServerSettings.workflowSkippedRunsKept`, as it is now.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn skipped_kept(&self) -> u64 {
        self.settings.as_ref().map_or(SKIPPED_KEPT, |settings| {
            settings.current().workflow_skipped_runs_kept.get() as u64
        })
    }

    /// What the sweep does about old runs.
    pub(crate) async fn prune(&self) -> Result<()> {
        let now = self.now();
        let at = now.format_iso();
        let ago = i64::try_from(PRUNE_AFTER.as_millis()).unwrap_or_default();
        let before = now
            .checked_add_millis(-ago)
            .map(DateTimeUtc::format_iso)
            .unwrap_or_default();
        let kept = self.skipped_kept();
        let gone = self
            .store
            .write(move |tx| -> Result<_> {
                journals(tx, &before, &at)?;
                skipped(tx, kept, SKIPPED_PRUNE_BATCH)
            })
            .await?;
        if let Some(run_id) = gone {
            // No watcher is no one to tell.
            let _ = self.changes.send(run_id);
        }
        Ok(())
    }
}
