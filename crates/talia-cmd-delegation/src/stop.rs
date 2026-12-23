//! Stops the tasks of a thread: all of them when it is stopped itself
//! (`stopDelegatedTasks`, `ThreadManagementService.ts:2158-2310`), or one that
//! is cancelled (`cancelDelegatedTask`, `Orchestrator.ts:20529-20612`).

use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use talia_contracts::{
    OrchestrationV2CommandThreadStop as ThreadStop, OrchestrationV2SubagentOrigin as Origin,
};
use talia_kernel::{
    DispatchError, DispatchOptions, EffectError, EffectHandler, EffectRequest, PendingEffect,
    RecordFilter, ThreadGuard, cause,
};
use talia_model::*;
use talia_prims::clock::timeout;
use talia_rules::{self as rules, WorkStatus};
use tokio_util::sync::CancellationToken;

use crate::Delegation;
use crate::complete::{After, News, child_controls, parent_of};
use crate::plan::{delivery_state, outstanding};
use crate::progress::{self, State};
use crate::support::{Scope, value};

type Delivery = talia_contracts::OrchestrationV2DelegatedCompletionTaskDeliveryState;
type Link = talia_contracts::OrchestrationV2LinkRequestStatus;

/// While the effect runs nothing else of the thread does, so a stop that hangs
/// gives up and is tried again (`EffectWorker.ts:769`).
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// Why the tasks of a thread end, and for whom.
#[derive(Clone)]
pub(crate) struct Stop {
    /// The stops are commands with ids derived from it, so a repeated one is one.
    pub command_id: CommandId,
    pub reason: Option<String>,
    /// The caller's modes. A thread above them stays as it is.
    pub mode_limit: Option<(RuntimeMode, ProviderInteractionMode)>,
}

impl Stop {
    fn options(&self) -> DispatchOptions {
        DispatchOptions {
            mode_limit: self.mode_limit,
            ..DispatchOptions::default()
        }
    }
}

/// What `thread.stop` would change in this child: work left out here goes on
/// (`childNeedsStop`).
fn needs_stop(child: &ThreadRecords) -> bool {
    let thread = &child.thread;
    if thread.deleted_at.is_some() {
        return false;
    }
    let latest = { child.runs.iter() }.rfind(|run| run.status != RunStatus::Queued);
    let limit = value(&thread.limit_recovery);
    let runs = child.runs.iter().any(|run| {
        matches!(
            run.status,
            RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Queued
        ) || outstanding(run).is_some()
    });
    let recovers = latest.is_some_and(|run| match run.status {
        RunStatus::Cancelled => true,
        RunStatus::Failed => {
            value(&run.restart_continuation_of_run_id).is_some()
                || limit.is_none_or(|limit| limit.run_id != run.id || limit.auto_resume)
        }
        _ => false,
    });
    let has_tasks = child.subagents.iter().any(|task| {
        let is_active = task.status.is_work_active();
        let is_owed = !matches!(
            delivery_state(task),
            Some(Delivery::Acknowledged | Delivery::Delivered | Delivery::Disposed)
        );
        match task.origin {
            Origin::ProviderNative => task.run_id.is_some() && is_active,
            Origin::AppOwned => is_active || (task.run_id.is_some() && is_owed),
        }
    });
    let watches = { value(&thread.pull_requests).into_iter().flatten() }
        .any(|link| value(&link.watch).is_some());
    let has_background_work = || {
        let work = rules::BackgroundWork {
            latest_run: latest,
            provider_threads: &child.provider_threads,
            turn_items: &child.turn_items,
            active_provider_thread_id: thread.active_provider_thread_id.as_ref(),
            has_active_run: None,
            runs: Some(&child.runs),
            pull_requests: &[],
            owning_instances: None,
        };
        !rules::pending_background_work(&work).is_empty()
    };
    let asks_for_link = { child.turn_items.iter() }.any(
        |item| matches!(item, TurnItem::LinkRequest(link) if link.link_status == Link::Pending),
    );
    runs || recovers
        || limit.is_some_and(|limit| limit.auto_resume)
        || watches
        || has_tasks
        || asks_for_link
        || has_background_work()
}

/// How far the child is once the turn that waits for its background work has
/// ended (`progressAfterTurn`).
fn after_turn(mut child: ThreadRecords) -> ThreadRecords {
    for run in &mut child.runs {
        if run.status == RunStatus::Waiting {
            run.status = RunStatus::Completed;
        }
    }
    child
}

/// The last run of this follow-up task.
fn follow_up_run<'a>(child: &'a ThreadRecords, task: &NodeId) -> Option<&'a Run> {
    let runs = child.runs.iter();
    runs.filter(|run| value(&run.delegated_task_id) == Some(task))
        .max_by_key(|run| run.ordinal)
}

/// The task has no result yet.
fn is_unsettled(child: &ThreadRecords, task: &NodeId) -> bool {
    match follow_up_run(child, task) {
        Some(run) => {
            let runs = progress::task_runs(child, task);
            rules::delegated_task_terminal_status(progress::run_outcome(run)).is_none()
                || progress::runs_await_work(&runs, &child.subagents, &child.provider_threads)
        }
        None => {
            let is_first = parent_of(&child.thread).is_some_and(|(_, first)| first == task);
            let child = after_turn(child.clone());
            is_first && progress::progress(&child, false).state != State::ResultAvailable
        }
    }
}

impl Delegation {
    /// Stops the children of a thread's tasks and theirs. Goes on after a
    /// failure and reports the first, or a refusal for the caller's modes. `held` is the lock of the thread itself, if
    /// the caller has it: its tasks in linked environments are ended by commands
    /// to this thread, which would wait for it for ever.
    pub(crate) fn stop_tasks<'a>(
        &'a self,
        thread_id: &'a ThreadId,
        stop: &'a Stop,
        held: Option<&'a ThreadGuard>,
    ) -> BoxFuture<'a, Result<(), DispatchError>> {
        Box::pin(async move {
            let records = self.records();
            let read = records.of(
                thread_id,
                &[RecordField::Subagents],
                RecordFilter::default(),
            );
            let tasks = read.await?.subagents;
            let own = || tasks.iter().filter(|task| task.origin == Origin::AppOwned);
            let active: HashSet<&ThreadId> = own()
                .filter(|task| task.status.is_work_active())
                .filter_map(|task| task.child_thread_id.as_ref())
                .collect();
            // Follow-ups share a child.
            let mut seen = HashSet::new();
            let mut result = Ok(());
            for task in own() {
                let stopped = match &task.child_thread_id {
                    None => self.stop_remote(task, stop, held).await,
                    Some(child_id) if !seen.insert(child_id) => continue,
                    Some(child_id) => {
                        let is_active = active.contains(child_id);
                        self.stop_child(child_id, is_active, stop).await
                    }
                };
                if let Err(error) = stopped {
                    tracing::warn!(
                        %thread_id,
                        task_id = %task.id,
                        error = &error as &dyn std::error::Error,
                        "could not stop a delegated task"
                    );
                    // A helper above the caller's modes is what the caller is
                    // told of, whatever else failed (upstream's `refused`).
                    let is_refusal = matches!(error, DispatchError::AboveModeLimit { .. });
                    if is_refusal || result.is_ok() {
                        result = Err(error);
                    }
                }
            }
            result
        })
    }

    /// A task in a linked environment ends here, and its follower then stops it
    /// there. One with its result keeps it, but its thread there may have gone on.
    async fn stop_remote(
        &self,
        task: &Subagent,
        stop: &Stop,
        held: Option<&ThreadGuard>,
    ) -> Result<(), DispatchError> {
        if value(&task.remote_child).is_none() {
            return Ok(());
        }
        let id = format!("{}:stop:{}", stop.command_id, task.id);
        let command_id = CommandId::new(id).expect("the id has a prefix");
        let (parent_thread_id, task_id) = (task.thread_id.clone(), task.id.clone());
        let command = match &task.result {
            Some(_) => InternalCommand::DelegatedTaskRemoteStop {
                command_id,
                parent_thread_id,
                task_id,
            },
            None => InternalCommand::DelegatedTaskRemoteComplete {
                command_id,
                parent_thread_id,
                task_id,
                status: RemoteOutcome::Interrupted,
                result: match &stop.reason {
                    None => "Stopped with its parent.".to_owned(),
                    Some(reason) => format!("Stopped with its parent: {reason}"),
                },
                executed_model: None,
                remote_result_run_id: None,
                stopped_there: None,
                stop_count: None,
            },
        };
        let dispatcher = self.services().dispatcher.get();
        let sent = match held {
            Some(lock) => dispatcher.dispatch_held_with(lock, command.into(), stop.options()),
            None => dispatcher.dispatch(command.into(), stop.options()),
        };
        sent.await.map(drop)
    }

    async fn stop_child(
        &self,
        child_id: &ThreadId,
        is_active: bool,
        stop: &Stop,
    ) -> Result<(), DispatchError> {
        let (mut stops, mut has_tasks) = (is_active, true);
        if !is_active {
            let fields = [
                RecordField::Runs,
                RecordField::ProviderThreads,
                RecordField::TurnItems,
                RecordField::Subagents,
            ];
            let filter = RecordFilter {
                turn_item_types: Some(vec![
                    "command_execution",
                    "dynamic_tool",
                    "subagent",
                    "link_request",
                ]),
                turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
                ..RecordFilter::default()
            };
            let child = self.records().of(child_id, &fields, filter).await?;
            stops = needs_stop(&child);
            let mut tasks = child.subagents.iter();
            has_tasks = tasks.any(|task| task.origin == Origin::AppOwned);
        }
        if stops {
            let id = format!("{}:stop:{child_id}", stop.command_id);
            let command = stop_thread(id, child_id, stop.reason.clone());
            let dispatcher = self.services().dispatcher.get();
            dispatcher.dispatch(command, stop.options()).await?;
        }
        if has_tasks {
            self.stop_tasks(child_id, stop, None).await?;
        }
        Ok(())
    }

    /// Stops a task's child and what it delegated, and marks the task: the run it
    /// is cancelled in ends it, whatever that run still does. Holds the parent's
    /// lock and then the child's, so that nothing starts there meanwhile.
    pub(crate) async fn cancel_task(
        &self,
        parent_id: &ThreadId,
        task_id: &NodeId,
        child_id: &ThreadId,
        stop: &Stop,
    ) -> Result<(), DispatchError> {
        let records = self.records();
        let dispatcher = self.services().dispatcher.get();
        let after: After = {
            let _parent = dispatcher.lock_thread(parent_id).await;
            let filter = RecordFilter {
                subagent_ids: Some(vec![task_id.clone()]),
                ..RecordFilter::default()
            };
            let parent = records.of(parent_id, &[RecordField::Subagents], filter);
            let task = parent.await?.subagents.into_iter().find(|task| {
                task.id == *task_id
                    && task.origin == Origin::AppOwned
                    && task.child_thread_id.as_ref() == Some(child_id)
                    && task.status.is_work_active()
            });
            let child = child_controls(&records, child_id).await?;
            let task = task.filter(|_| is_unsettled(&child, task_id));

            let lock = dispatcher.lock_thread(child_id).await;
            self.stop_tasks(child_id, stop, Some(&lock)).await?;
            let child = after_turn(child_controls(&records, child_id).await?);
            let run = follow_up_run(&child, task_id)
                .or_else(|| {
                    let live = child.runs.iter().filter(|run| rules::is_live_run(run));
                    live.max_by_key(|run| run.ordinal)
                })
                .or_else(|| progress::progress(&child, false).result_run);
            let now = records.env.now();
            let marked = task.zip(run).map(|(task, run)| {
                let task = Subagent {
                    cancelled_run_id: Some(Some(run.id.clone())),
                    updated_at: now,
                    ..task
                };
                let mut scope = Scope::new(parent_id, now);
                scope.node_id = Some(task_id.clone());
                Box::new(scope.draft(EventBody::SubagentUpdated(Box::new(task))))
            });
            let command = stop_thread(stop.command_id.to_string(), child_id, stop.reason.clone());
            let options = DispatchOptions {
                also: marked,
                ..stop.options()
            };
            dispatcher
                .dispatch_held_with(&lock, command, options)
                .await?;
            drop(lock);
            self.finalize(child_id, News::default()).await?
        };
        self.dismiss(child_id, after).await;
        Ok(())
    }
}

fn stop_thread(id: String, thread_id: &ThreadId, reason: Option<String>) -> Command {
    ClientCommand::ThreadStop(ThreadStop {
        r#type: Default::default(),
        command_id: CommandId::new(id).expect("the id has a prefix"),
        thread_id: thread_id.clone(),
        reason: reason.map(Some),
        // The caller does that, below as well.
        stop_delegated_tasks: Some(Some(false)),
    })
    .into()
}

/// `delegated-tasks.stop`: the tasks of a thread whose user pressed Stop.
#[async_trait]
impl EffectHandler for Delegation {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let EffectRequest::DelegatedTasksStop { reason } = &effect.request else {
            return Err(EffectError {
                message: format!("{} is not an effect of delegated tasks", effect.id),
                retry: false,
                cause: None,
            });
        };
        let stop = Stop {
            command_id: effect.command_id.clone(),
            reason: reason.clone(),
            mode_limit: None,
        };
        let clock = self.services().env.get().clock.clone();
        let stopping = self.stop_tasks(&effect.thread_id, &stop, None);
        let stopping = timeout(clock.as_ref(), STOP_TIMEOUT, stopping);
        match cancelled.run_until_cancelled(stopping).await {
            None | Some(Some(Ok(()))) => Ok(()),
            Some(Some(Err(error))) => Err(EffectError {
                message: error.to_string(),
                retry: true,
                cause: Some(cause(error)),
            }),
            Some(None) => Err(EffectError {
                message: "Timed out after 30s.".to_owned(),
                retry: true,
                cause: None,
            }),
        }
    }
}
