//! `t3_thread_wait` with `untilDelegatedWorkSettled`: the run that answers for
//! a run's work (`delegatedWorkResult`, `ThreadManagementService.ts`).

use std::collections::HashSet;

use talia_contracts::OrchestrationV2NotificationSource as NotificationSource;
use talia_kernel::{DelegatedWork, DispatchError, RecordFilter};
use talia_model::*;
use talia_rules as rules;

use crate::Delegation;
use crate::progress::{self, State};
use crate::support::value;

/// The runs that do not belong to the work of `anchor`: what an earlier run left
/// open, and what a message sent after it started. A later run counts when it
/// continues a counted run or wakes for one.
fn dropped_runs(runs: &[Run], anchor: &Run, later: &[Message]) -> HashSet<RunId> {
    let mut continued = HashSet::new();
    let mut ancestor = value(&anchor.restart_continuation_of_run_id);
    while let Some(id) = ancestor {
        if !continued.insert(id.clone()) {
            break;
        }
        let found = runs.iter().find(|run| run.id == *id);
        ancestor = found.and_then(|run| value(&run.restart_continuation_of_run_id));
    }
    let mut dropped: HashSet<RunId> = { runs.iter() }
        .filter(|run| run.ordinal < anchor.ordinal && !continued.contains(&run.id))
        .map(|run| run.id.clone())
        .collect();
    let mut after: Vec<&Run> = { runs.iter() }
        .filter(|run| run.ordinal > anchor.ordinal)
        .collect();
    after.sort_by_key(|run| run.ordinal);
    for run in after {
        if let Some(of) = value(&run.restart_continuation_of_run_id) {
            if dropped.contains(of) {
                dropped.insert(run.id.clone());
            }
            continue;
        }
        let own: Vec<&Message> = { later.iter() }
            .filter(|message| message.run_id.as_ref() == Some(&run.id))
            .collect();
        let wakes: Vec<&RunId> = { own.iter() }
            .filter_map(|message| match value(&message.delegated_completion) {
                Some(completion) => Some(&completion.parent_run_id),
                None => value(&message.notification)
                    .and_then(|notification| value(&notification.source_run_id)),
            })
            .collect();
        if wakes.iter().any(|parent| !dropped.contains(*parent)) {
            continue;
        }
        let asks = own.iter().any(|m| value(&m.notification).is_none());
        if !wakes.is_empty() || asks {
            dropped.insert(run.id.clone());
        }
    }
    dropped
}

impl Delegation {
    pub(super) async fn work_result_of(
        &self,
        thread_id: &ThreadId,
        run: &Run,
        anchor: Option<&Run>,
    ) -> Result<DelegatedWork, DispatchError> {
        // A named run removed before it started has no work.
        if anchor.is_some() && rules::never_started(run) {
            return Ok(DelegatedWork {
                result: Some(run.clone()),
                runs: Vec::new(),
            });
        }
        let records = self.records();
        let fields = [
            RecordField::Runs,
            RecordField::Messages,
            RecordField::Subagents,
            RecordField::ProviderThreads,
        ];
        let filter = RecordFilter {
            message_roles: Some(vec!["user"]),
            ..RecordFilter::default()
        };
        let mut kept = records.of(thread_id, &fields, filter).await?;
        // Of the messages only a monitor's count here
        // (`monitorNotificationsOnly`, which the reads do not do).
        kept.messages.retain(|message| {
            let notification = value(&message.notification);
            notification.is_some_and(|it| matches!(it.source, NotificationSource::Monitor(_)))
        });
        let mut dropped = HashSet::new();
        if let Some(anchor) = anchor {
            let later: Vec<RunId> = { kept.runs.iter() }
                .filter(|run| run.ordinal > anchor.ordinal)
                .map(|run| run.id.clone())
                .collect();
            let messages = if later.is_empty() {
                Vec::new()
            } else {
                let filter = RecordFilter {
                    message_roles: Some(vec!["user"]),
                    message_run_ids: Some(later),
                    ..RecordFilter::default()
                };
                let found = records.of(thread_id, &[RecordField::Messages], filter);
                found.await?.messages
            };
            dropped = dropped_runs(&kept.runs, anchor, &messages);
        }
        let stays = |run: Option<&RunId>| run.is_none_or(|id| !dropped.contains(id));
        kept.runs.retain(|run| stays(Some(&run.id)));
        kept.messages.retain(|m| stays(m.run_id.as_ref()));
        kept.subagents.retain(|task| stays(task.run_id.as_ref()));
        for thread in &mut kept.provider_threads {
            let tasks = &mut thread.pending_background_tasks;
            tasks.retain(|task| stays(progress::background_task_run(task)));
        }
        let result = self.settled_run(thread_id, &kept, dropped.is_empty());
        let result = result.await?;
        Ok(DelegatedWork {
            result,
            runs: kept.runs,
        })
    }

    /// The run that answers for the work in `kept`, once all of it settled.
    /// `whole` when nothing of the thread was left out.
    async fn settled_run(
        &self,
        thread_id: &ThreadId,
        kept: &ThreadRecords,
        whole: bool,
    ) -> Result<Option<Run>, DispatchError> {
        let progress = progress::progress(kept, false);
        // A thread rolled back past all its work has no answer to wait for.
        if progress.result_run.is_none() && kept.runs.iter().all(progress::is_terminal) {
            return Ok(kept.runs.iter().max_by_key(|run| run.ordinal).cloned());
        }
        let Some(result) = progress.result_run else {
            return Ok(None);
        };
        if progress.state != State::ResultAvailable {
            return Ok(None);
        }
        if whole {
            let pending = self.result_pending(thread_id, None).await?;
            return Ok((!pending).then(|| result.clone()));
        }
        for run in &kept.runs {
            let counts = run.id == result.id || rules::run_ran_after(run, result);
            if counts && self.records().awaits_continuation(run).await? {
                return Ok(None);
            }
        }
        Ok(Some(result.clone()))
    }
}
