//! `thread.auto-settle` (`Orchestrator.ts`): the sweep's request to settle,
//! checked again against what is stored under the thread's lock. What passes
//! is decided as `thread.settle`.

use async_trait::async_trait;
use talia_app::{Need, Want};
use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2AppThreadSettledOverride as Settled, OrchestrationV2CommandThreadSettle,
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2TurnItemStatus as TurnItemStatus,
};
use talia_kernel::{
    CommandHandler, Decide, DispatchError, EffectStatus, ImportedWork, RecordFilter, SettingsReader,
};
use talia_model::{
    ClientCommand, Command, RecordField, Run, RunStatus, ThreadId, Timestamp, TurnItem,
};
use talia_rules::TurnItemFields;
use talia_store::Store;

use crate::limits::{self, Asked, Step};
use crate::rules::QUEUED_TURN_START_GRACE_MS;

#[derive(Default)]
pub struct AutoSettle {
    /// A delegated thread that waits for a usage limit to reset is not
    /// settled. `None` where nothing resumes.
    pub limits: Option<Waiting>,
}

/// What says whether a thread waits for a usage limit to reset.
pub struct Waiting {
    pub store: Need<Store>,
    pub settings: Need<dyn SettingsReader>,
    pub imported: Want<dyn ImportedWork>,
}

impl AutoSettle {
    /// Whether the thread is recorded as waiting to be continued, or the next
    /// tick of recovery will record it.
    async fn waits(&self, cx: &mut Decide<'_>, id: &ThreadId) -> Result<bool, DispatchError> {
        let Some(waiting) = &self.limits else {
            return Ok(false);
        };
        let now = cx.now();
        let settings = waiting.settings.get().current();
        let asked = Asked {
            now,
            auto_resume: settings.auto_resume_limited_threads,
            snooze: settings.snooze_limited_threads,
            include_pending_resumes: true,
        };
        let only = id.clone();
        let found = waiting
            .store
            .get()
            .read(move |conn| limits::limited(conn, Some(&only), asked))
            .await
            .map_err(|error| DispatchError::Projection {
                thread_id: id.clone(),
                cause: Some(talia_kernel::cause(error)),
            })?;
        let Some(limited) = found.first() else {
            return Ok(false);
        };
        if limited.is_armed() {
            return Ok(true);
        }
        // Nothing here goes on with a run of the server this home came from.
        if limits::is_the_others(waiting.imported.get(), limited) {
            return Ok(false);
        }
        let step = limited.step(asked.auto_resume, now.epoch_millis(), asked.snooze);
        let Some(Step::Arm {
            run_id,
            auto_resume: true,
            ..
        }) = step
        else {
            return Ok(false);
        };
        let filter = RecordFilter {
            turn_item_types: Some(vec!["run_interrupt_request"]),
            ..RecordFilter::default()
        };
        let records = cx.records(id, &[RecordField::TurnItems], filter).await?;
        Ok(!limits::stop_reached(&records.turn_items, &run_id))
    }
}

#[async_trait]
impl CommandHandler for AutoSettle {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let auto = match command {
            Command::Client(client) => match client.as_ref() {
                ClientCommand::ThreadAutoSettle(auto) => Some(auto),
                _ => None,
            },
            _ => None,
        };
        let Some(auto) = auto else {
            return Err(cx.reject(command, "Only automatic settlement is decided here."));
        };
        let id = &auto.thread_id;
        let projection = |cause| DispatchError::Projection {
            thread_id: id.clone(),
            cause,
        };
        let thread = cx
            .reads
            .find_thread(id)
            .await
            .map_err(|error| projection(Some(talia_kernel::cause(error))))?
            .ok_or_else(|| projection(None))?;
        let now = cx.now();
        let snoozed_until = thread.snoozed_until.flatten();
        // An explicit "keep active" holds, except over a snooze that still
        // runs and a finished pull request.
        let kept_active = thread.settled_override == Some(Settled::Active)
            && (auto.settled_at.is_none() || snoozed_until.is_none_or(|until| until <= now));
        if thread.settled_override == Some(Settled::Settled)
            || kept_active
            || thread.updated_at > auto.snapshot_at
        {
            return Err(cx.reject(
                command,
                format!("Thread {id} changed before automatic settlement."),
            ));
        }
        let records = cx
            .records(
                id,
                &[RecordField::Runs, RecordField::RuntimeRequests],
                RecordFilter {
                    runtime_request_statuses: Some(vec!["pending"]),
                    ..RecordFilter::default()
                },
            )
            .await?;
        if !records.runtime_requests.is_empty() {
            return Err(cx.reject(command, "The thread is waiting for a runtime request."));
        }
        let latest = talia_rules::latest_executed_run(&records.runs);
        // A continuation cancelled by another restart before it started is not
        // the latest run that ran, so follow the chain.
        if let Some(latest) = latest {
            let continuation = latest_continuation(&records.runs, latest);
            let effect = format!("effect:restart-continuation:{}", continuation.id);
            let stored = cx
                .reads
                .stored_effect(&effect)
                .await
                .map_err(|error| projection(Some(talia_kernel::cause(error))))?;
            let waits = match stored {
                Some(effect) => {
                    matches!(effect.status, EffectStatus::Pending | EffectStatus::Running)
                }
                None => starts_again(cx, id, continuation, now).await?,
            };
            if waits {
                return Err(cx.reject(command, "The thread is waiting for a restart continuation."));
            }
        }
        let delegated = thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
            || matches!(thread.delegated_from, Some(Some(_)));
        if delegated
            && let Some(run) = latest.filter(|run| {
                run.status == RunStatus::Failed
                    && run.provider_instance_id == thread.provider_instance_id
            })
        {
            let filter = RecordFilter {
                turn_item_types: Some(vec!["error"]),
                turn_item_statuses: Some(vec!["failed"]),
                turn_item_run_id: Some(run.id.clone()),
                ..RecordFilter::default()
            };
            let items = cx.records(id, &[RecordField::TurnItems], filter).await?;
            let limited = talia_rules::latest_root_provider_failure(Some(run), &items.turn_items)
                .is_some_and(|failure| failure.class == FailureClass::UsageLimit);
            if limited && self.waits(cx, id).await? {
                let why = "The delegated thread is waiting for usage-limit recovery.";
                return Err(cx.reject(command, why));
            }
        }
        // The completion reaction starts or holds the queue just after a run
        // ends; settling first would cancel a wake it was about to start.
        let ended_at = latest.and_then(|run| run.completed_at);
        if let Some(ended_at) = ended_at
            && records
                .runs
                .iter()
                .any(|run| run.status == RunStatus::Queued)
            && (now.epoch_millis() - ended_at.epoch_millis()).abs() < QUEUED_TURN_START_GRACE_MS
        {
            return Err(cx.reject(
                command,
                format!("Thread {id} has a queued run that may still start."),
            ));
        }
        let settle = ClientCommand::ThreadSettle(OrchestrationV2CommandThreadSettle {
            r#type: Default::default(),
            command_id: auto.command_id.clone(),
            thread_id: id.clone(),
            expected_latest_run_id: None,
            settled_at: auto.settled_at,
        });
        cx.auto_settle = true;
        let settled = cx.nested(&Command::from(settle)).await;
        cx.auto_settle = false;
        settled
    }
}

/// Whether a continuation that failed to start is about to be started again.
/// The failure and the retry are committed one after the other, so for as long
/// as a queued run may take to start, the failure counts as the retry
/// (`restartBlocksAutoSettlement`).
async fn starts_again(
    cx: &mut Decide<'_>,
    id: &ThreadId,
    run: &Run,
    now: Timestamp,
) -> Result<bool, DispatchError> {
    let recent = run.completed_at.is_some_and(|ended| {
        (now.epoch_millis() - ended.epoch_millis()).abs() < QUEUED_TURN_START_GRACE_MS
    });
    if run.status != RunStatus::Failed || talia_rules::continued_run(run).is_none() || !recent {
        return Ok(false);
    }
    let fields = [
        RecordField::Runs,
        RecordField::ProviderTurns,
        RecordField::TurnItems,
    ];
    let filter = RecordFilter {
        turn_item_types: Some(vec!["error", "run_interrupt_request"]),
        turn_item_run_ids: Some(vec![Some(run.id.clone())]),
        ..RecordFilter::default()
    };
    let records = cx.records(id, &fields, filter).await?;
    let stopped = records.turn_items.iter().any(|item| {
        matches!(item, TurnItem::RunInterruptRequest(_))
            && item.status() != TurnItemStatus::Cancelled
    });
    Ok(!stopped && talia_rules::continuation_start_retry(&records, run).is_some())
}

/// `latestRestartContinuation`.
fn latest_continuation<'a>(runs: &'a [Run], run: &'a Run) -> &'a Run {
    let mut current = run;
    for _ in 0..runs.len() {
        let next = runs.iter().find(|candidate| {
            matches!(&candidate.restart_continuation_of_run_id, Some(Some(of)) if *of == current.id)
        });
        let Some(next) = next else {
            break;
        };
        current = next;
    }
    current
}
