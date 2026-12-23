//! The runs that finished, for the metrics (`RunMetrics.ts`): each once,
//! counted when the write that ends it is committed. A rollback rewrites runs
//! that had already ended, so `rolled_back` is no outcome.

use std::collections::{HashSet, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use talia_model::{EventBody, StoredEvent};
use talia_prims::meter;
use talia_store::WriteTx;
use talia_store::rusqlite::OptionalExtension as _;

const REMEMBERED: usize = 4096;

/// The runs already counted, the oldest forgotten first.
#[derive(Default)]
pub(crate) struct Counted(Mutex<(HashSet<String>, VecDeque<String>)>);

impl Counted {
    fn first(&self, run: &str) -> bool {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !all.0.insert(run.to_owned()) {
            return false;
        }
        all.1.push_back(run.to_owned());
        if all.1.len() > REMEMBERED
            && let Some(oldest) = all.1.pop_front()
        {
            all.0.remove(&oldest);
        }
        true
    }
}

pub(crate) struct Outcome {
    run: String,
    provider: String,
    family: Option<&'static str>,
    status: &'static str,
    delegated: bool,
    queue_wait: Option<Duration>,
    duration: Option<Duration>,
}

/// Provider and server clocks can disagree: the outcome is kept, not an
/// impossible wait.
fn elapsed(start: i64, end: i64) -> Option<Duration> {
    u64::try_from(end.checked_sub(start)?)
        .ok()
        .map(Duration::from_millis)
}

/// Whether the thread is a subagent's. A lineage that cannot be read does not
/// hold up the write.
fn subagent(tx: &WriteTx<'_>, thread: &str) -> bool {
    let read = tx
        .prepare_cached(
            "SELECT json_extract(payload_json, '$.lineage.relationshipToParent') \
             FROM orchestration_v2_projection_threads WHERE thread_id = ?1",
        )
        .and_then(|mut statement| {
            statement
                .query_row([thread], |row| row.get::<_, Option<String>>(0))
                .optional()
        });
    matches!(read, Ok(Some(Some(relation))) if relation == "subagent")
}

/// What the events of one write say of runs that ended.
pub(crate) fn outcomes(tx: &WriteTx<'_>, events: &[std::sync::Arc<StoredEvent>]) -> Vec<Outcome> {
    if !meter::installed() {
        return Vec::new();
    }
    let finished = events.iter().filter_map(|stored| {
        let EventBody::RunUpdated(run) = &stored.event.draft.body else {
            return None;
        };
        let status = serde_json::to_value(&run.status).ok()?;
        let status = ["completed", "failed", "cancelled", "interrupted"]
            .into_iter()
            .find(|ended| status.as_str() == Some(ended))?;
        Some((run, status))
    });
    finished
        .map(|(run, status)| {
            let requested = run.requested_at.epoch_millis();
            let started = run.started_at.as_ref().map(|at| at.epoch_millis());
            let completed = run.completed_at.as_ref().map(|at| at.epoch_millis());
            Outcome {
                run: run.id.as_str().to_owned(),
                provider: run.provider_instance_id.as_str().to_owned(),
                family: meter::model_family(run.model_selection.model.as_str()),
                status,
                delegated: run.delegated_task_id.is_some() || subagent(tx, run.thread_id.as_str()),
                queue_wait: started.and_then(|started| elapsed(requested, started)),
                duration: started
                    .zip(completed)
                    .and_then(|(started, completed)| elapsed(started, completed)),
            }
        })
        .collect()
}

pub(crate) fn record(counted: &Counted, outcomes: &[Outcome]) {
    for outcome in outcomes {
        if !counted.first(&outcome.run) {
            continue;
        }
        let mut labels = vec![("provider", outcome.provider.as_str())];
        if let Some(family) = outcome.family {
            labels.push(("modelFamily", family));
        }
        labels.push(("outcome", outcome.status));
        let delegated = if outcome.delegated { "true" } else { "false" };
        labels.push(("delegated", delegated));
        meter::count(&meter::RUNS, &labels);
        if let Some(wait) = outcome.queue_wait {
            meter::time(&meter::RUN_QUEUE_WAIT, &labels, wait);
        }
        if let Some(duration) = outcome.duration {
            meter::time(&meter::RUN_DURATION, &labels, duration);
        }
    }
}
