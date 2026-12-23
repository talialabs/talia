//! `prepared-run.progress`, `prepared-run.release`, `prepared-run.fail` and
//! `prepared-run.retry` (`Orchestrator.ts:14843-15245`): what a run that waits
//! for its folder shows, its two ends, and waiting again after one failed or
//! was stopped. Whoever sends the retry starts the preparation itself.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use talia_contracts::OrchestrationV2ThreadHandoff as Handoff;
use talia_kernel::{
    CommandHandler, Decide, DispatchError, EffectRequest, RecordFilter, RootScopeInput, cause,
};
use talia_model::*;

use crate::launch::Services;

/// The input of the turn item that shows the preparation.
const PREPARATION_INPUT: &str = "Preparing workspace";

pub struct PreparedRuns(Services);

impl PreparedRuns {
    pub fn handler(services: Services) -> Arc<dyn CommandHandler> {
        Arc::new(Self(services))
    }
}

/// The records of a run that waits, or waited, for its folder.
struct Waiting {
    run: Run,
    attempt: RunAttempt,
    root: Node,
    provider_thread: ProviderThread,
    item: Box<talia_contracts::OrchestrationV2TurnItemCommandExecution>,
}

/// `preparedRunState`: `None` when a record of the run is missing or `takes`
/// says no to its status.
async fn prepared(
    cx: &mut Decide<'_>,
    command: &Command,
    run_id: &RunId,
    types: Vec<&'static str>,
    takes: fn(&RunStatus) -> bool,
) -> Result<(ThreadRecords, Option<Waiting>), DispatchError> {
    let filter = RecordFilter {
        turn_item_types: Some(types),
        turn_item_run_id: Some(run_id.clone()),
        ..RecordFilter::default()
    };
    let fields = [
        RecordField::Runs,
        RecordField::Attempts,
        RecordField::Nodes,
        RecordField::ProviderThreads,
        RecordField::TurnItems,
    ];
    let records = cx.records(command.thread_id(), &fields, filter).await?;
    let found = || {
        let run = records.runs.iter().find(|run| run.id == *run_id)?.clone();
        if !takes(&run.status) {
            return None;
        }
        let attempt = records
            .attempts
            .iter()
            .find(|attempt| Some(&attempt.id) == run.active_attempt_id.as_ref())?
            .clone();
        let root = records
            .nodes
            .iter()
            .find(|node| Some(&node.id) == run.root_node_id.as_ref())?
            .clone();
        let provider_thread = records
            .provider_threads
            .iter()
            .find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref())?
            .clone();
        let item = records.turn_items.iter().find_map(|item| match item {
            TurnItem::CommandExecution(item)
                if item.run_id.as_ref() == Some(run_id) && item.input == PREPARATION_INPUT =>
            {
                Some(item.clone())
            }
            _ => None,
        })?;
        Some(Waiting {
            run,
            attempt,
            root,
            provider_thread,
            item,
        })
    };
    let found = found();
    Ok((records, found))
}

async fn waiting(
    cx: &mut Decide<'_>,
    command: &Command,
    run_id: &RunId,
) -> Result<(ThreadRecords, Waiting), DispatchError> {
    let preparing = |status: &RunStatus| *status == RunStatus::Preparing;
    let types = vec!["command_execution"];
    match prepared(cx, command, run_id, types, preparing).await? {
        (records, Some(waiting)) => Ok((records, waiting)),
        _ => {
            let why = format!("Run {run_id} is not awaiting workspace preparation.");
            Err(cx.fail(command, cause(why)))
        }
    }
}

/// A record from its JSON; a failure is a bug here, reported as the command's.
fn record<T: serde::de::DeserializeOwned>(
    cx: &Decide<'_>,
    command: &Command,
    value: serde_json::Value,
) -> Result<T, DispatchError> {
    serde_json::from_value(value).map_err(|error| cx.fail(command, cause(error)))
}

/// The events of a preparation's end, all about the run and its root node.
fn emit<const N: usize>(
    cx: &mut Decide<'_>,
    command: &Command,
    run: &Run,
    node_id: &NodeId,
    bodies: [EventBody; N],
) {
    let now = cx.now();
    for body in bodies {
        cx.emit(
            EventDraft::new(command.thread_id().clone(), now, body)
                .run(run.id.clone())
                .node(node_id.clone())
                .instance(run.provider_instance_id.clone()),
        );
    }
}

#[async_trait]
impl CommandHandler for PreparedRuns {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let client = match command {
            Command::Client(client) => Some(client.as_ref()),
            _ => None,
        };
        match client {
            Some(ClientCommand::PreparedRunProgress(progress)) => {
                let title = match json!(progress.phase) == "worktree" {
                    true => "Preparing worktree",
                    false => "Starting setup script",
                };
                show_progress(cx, command, &progress.run_id, title).await
            }
            Some(ClientCommand::PreparedRunRelease(release)) => {
                self.release(cx, command, &release.run_id).await
            }
            Some(ClientCommand::PreparedRunFail(fail)) => {
                fail_run(cx, command, &fail.run_id, &fail.failure).await
            }
            Some(ClientCommand::PreparedRunRetry(retry)) => {
                retry_run(cx, command, &retry.run_id).await
            }
            _ => Err(cx.reject(
                command,
                format!("{} is not available on this server yet", command.kind()),
            )),
        }
    }
}

impl PreparedRuns {
    async fn release(
        &self,
        cx: &mut Decide<'_>,
        command: &Command,
        run_id: &RunId,
    ) -> Result<(), DispatchError> {
        let (
            records,
            Waiting {
                mut run,
                mut root,
                provider_thread,
                mut item,
                ..
            },
        ) = waiting(cx, command, run_id).await?;
        let now = cx.now();
        let thread = &records.thread;
        let cwd = self
            .checkpoint_cwd(thread, &run.model_selection)
            .await
            .map_err(|error| cx.fail(command, error))?;
        let scope = match self.0.scopes.get() {
            Some(scopes) => scopes
                .prepare_root_run_scope(RootScopeInput {
                    thread_id: thread.id.clone(),
                    run_id: run.id.clone(),
                    root_node_id: root.id.clone(),
                    provider_thread_id: provider_thread.id.clone(),
                    cwd,
                    created_at: now,
                })
                .await
                .map_err(|error| cx.fail(command, error))?,
            None => record(
                cx,
                command,
                json!({
                    "id": derive::checkpoint_scope(&thread.id, "root"),
                    "threadId": thread.id,
                    "runId": run.id,
                    "nodeId": root.id,
                    "parentScopeId": null,
                    "providerThreadId": provider_thread.id,
                    "kind": "root_run",
                    "ordinalWithinParent": 0,
                    "advancesAppRunCount": true,
                    "cwd": cwd,
                    "createdAt": now,
                }),
            )?,
        };
        root.checkpoint_scope_id = Some(scope.id.clone());
        item.status = record(cx, command, json!("completed"))?;
        item.title = Some("Workspace ready".to_owned());
        item.output = Some(Some("Workspace preparation completed.".to_owned()));
        item.exit_code = Some(Some(0));
        item.completed_at = Some(now);
        item.updated_at = now;
        run.status = record(cx, command, json!("starting"))?;
        emit(
            cx,
            command,
            &run,
            &root.id,
            [
                EventBody::CheckpointScopeCreated(Box::new(scope)),
                EventBody::NodeUpdated(Box::new(root.clone())),
                EventBody::TurnItemUpdated(Box::new(TurnItem::CommandExecution(item))),
                EventBody::RunUpdated(Box::new(run.clone())),
            ],
        );
        cx.effect(
            command,
            &format!("provider-turn.start:{}", run.id),
            EffectRequest::TurnStart {
                run_id: run.id.clone(),
            },
        );
        Ok(())
    }

    /// The folder the run's checkpoints are taken in (`RuntimePolicy.resolve`
    /// without the workspace's other folders).
    async fn checkpoint_cwd(
        &self,
        thread: &Thread,
        selection: &ModelSelection,
    ) -> Result<String, talia_kernel::Cause> {
        if let Some(policy) = self.0.policy.get() {
            let policy = policy.resolve(thread, selection, false).await?;
            if let Some(cwd) = policy.cwd {
                return Ok(cwd);
            }
        }
        if let Some(path) = &thread.worktree_path {
            return Ok(path.clone().into());
        }
        if let Some(projects) = self.0.projects.get()
            && let Some(folder) = projects.workspace_root(&thread.project_id).await?
        {
            return Ok(folder);
        }
        Ok(self.0.options.get().cwd.to_string_lossy().into_owned())
    }
}

async fn show_progress(
    cx: &mut Decide<'_>,
    command: &Command,
    run_id: &RunId,
    title: &str,
) -> Result<(), DispatchError> {
    let (
        _,
        Waiting {
            run,
            root,
            mut item,
            ..
        },
    ) = waiting(cx, command, run_id).await?;
    item.title = Some(title.to_owned());
    item.updated_at = cx.now();
    let item = TurnItem::CommandExecution(item);
    let shown = EventBody::TurnItemUpdated(Box::new(item));
    emit(cx, command, &run, &root.id, [shown]);
    Ok(())
}

async fn fail_run(
    cx: &mut Decide<'_>,
    command: &Command,
    run_id: &RunId,
    failure: &ProviderFailure,
) -> Result<(), DispatchError> {
    let (
        records,
        Waiting {
            mut run,
            mut attempt,
            mut root,
            provider_thread,
            mut item,
        },
    ) = waiting(cx, command, run_id).await?;
    let now = cx.now();
    let thread_id = command.thread_id();
    let next = cx
        .reads
        .next_turn_item_ordinal(thread_id)
        .await
        .map_err(|error| DispatchError::Projection {
            thread_id: thread_id.clone(),
            cause: Some(cause(error)),
        })?;
    let ordinal = records
        .turn_items
        .iter()
        .map(|item| json!(item)["ordinal"].as_u64().map_or(0, |n| n + 1))
        .fold(next, u64::max);
    let mut failure = json!(failure);
    failure["code"] = json!("workspace_preparation_failed");
    let error: TurnItem = record(
        cx,
        command,
        json!({
            "id": derive::turn_item_from_provider_item(
                &provider_thread.driver,
                &format!("workspace-preparation-failure:{}", run.id),
            ),
            "threadId": thread_id,
            "runId": run.id,
            "nodeId": root.id,
            "providerThreadId": provider_thread.id,
            "providerTurnId": null,
            "nativeItemRef": null,
            "parentItemId": null,
            "ordinal": ordinal,
            "status": "failed",
            "title": "Workspace preparation failed",
            "startedAt": now,
            "completedAt": now,
            "updatedAt": now,
            "type": "error",
            "failure": failure,
        }),
    )?;

    attempt.status = record(cx, command, json!("failed"))?;
    attempt.completed_at = Some(now);
    root.status = record(cx, command, json!("failed"))?;
    root.completed_at = Some(now);
    let message = failure["message"].as_str().unwrap_or_default().to_owned();
    item.status = record(cx, command, json!("failed"))?;
    item.title = Some("Workspace preparation failed".to_owned());
    item.output = Some(Some(message));
    item.exit_code = Some(Some(1));
    item.completed_at = Some(now);
    item.updated_at = now;
    run.status = record(cx, command, json!("failed"))?;
    run.completed_at = Some(now);

    emit(
        cx,
        command,
        &run,
        &root.id,
        [
            EventBody::RunAttemptUpdated(Box::new(attempt)),
            EventBody::NodeUpdated(Box::new(root.clone())),
            EventBody::TurnItemUpdated(Box::new(TurnItem::CommandExecution(item))),
            EventBody::TurnItemUpdated(Box::new(error)),
            EventBody::RunUpdated(Box::new(run.clone())),
        ],
    );
    Ok(())
}

/// `dispatchPreparedRunRetry`: the run is used again, so what told of its end
/// is set aside and the messages it held follow it again.
async fn retry_run(
    cx: &mut Decide<'_>,
    command: &Command,
    run_id: &RunId,
) -> Result<(), DispatchError> {
    let types = vec![
        "command_execution",
        "error",
        "run_interrupt_request",
        "run_interrupt_result",
    ];
    let ended = |status: &RunStatus| matches!(status, RunStatus::Failed | RunStatus::Interrupted);
    let (records, found) = prepared(cx, command, run_id, types, ended).await?;
    let thread = &records.thread;
    let moved = |label: &str, departed| DispatchError::ThreadMoved {
        command_id: command.command_id().clone(),
        thread_id: command.thread_id().clone(),
        label: label.to_owned(),
        departed,
    };
    match thread.handoff.as_ref().and_then(Option::as_ref) {
        Some(Handoff::Variant1(departing)) => return Err(moved(&departing.label, false)),
        Some(Handoff::Variant2(departed)) => return Err(moved(&departed.label, true)),
        _ => {}
    }
    let items: Vec<serde_json::Value> = records.turn_items.iter().map(|i| json!(i)).collect();
    let failure = items.iter().position(|item| {
        item["type"] == "error"
            && item["status"] == "failed"
            && item["failure"]["code"] == "workspace_preparation_failed"
    });
    let none = || {
        cause(format!(
            "Run {run_id} has no workspace preparation to retry."
        ))
    };
    let can_retry = |state: &Waiting| {
        let Some(strategy) = state
            .run
            .workspace_preparation
            .as_ref()
            .and_then(Option::as_ref)
        else {
            return false;
        };
        let was = match state.run.status {
            RunStatus::Interrupted => {
                json!(strategy)["type"] == "worktree"
                    && state.run.started_at.is_none()
                    && json!(state.item.status) == "interrupted"
            }
            _ => failure.is_some(),
        };
        was && thread.archived_at.is_none() && thread.deleted_at.is_none()
    };
    let Some(state) = found.filter(can_retry) else {
        return Err(cx.fail(command, none()));
    };
    let other_active = records
        .runs
        .iter()
        .any(|run| run.id != state.run.id && talia_rules::is_active_run(run));
    if other_active {
        return Err(cx.fail(command, cause("Another run is active on this thread.")));
    }
    let now = cx.now();
    let Waiting {
        mut run,
        mut attempt,
        mut root,
        mut item,
        ..
    } = state;
    let stopped = run.status == RunStatus::Interrupted;
    let mut bodies = Vec::new();
    // An earlier Stop must not apply to the run any more.
    for (index, value) in items.into_iter().enumerate() {
        let interrupt =
            value["type"] == "run_interrupt_request" || value["type"] == "run_interrupt_result";
        if Some(index) != failure && !(stopped && interrupt) {
            continue;
        }
        let mut value = value;
        value["status"] = json!("cancelled");
        value["updatedAt"] = json!(now);
        let set_aside: TurnItem = record(cx, command, value)?;
        bodies.push(EventBody::TurnItemUpdated(Box::new(set_aside)));
    }
    item.output = None;
    item.exit_code = None;
    item.output_indicates_failure = None;
    item.status = record(cx, command, json!("running"))?;
    item.title = Some(PREPARATION_INPUT.to_owned());
    item.completed_at = None;
    item.updated_at = now;
    attempt.status = record(cx, command, json!("pending"))?;
    attempt.completed_at = None;
    root.status = record(cx, command, json!("pending"))?;
    root.completed_at = None;
    let latest = talia_rules::latest_executed_run(&records.runs).map(|run| run.id.clone());
    run.status = record(cx, command, json!("preparing"))?;
    run.completed_at = None;
    bodies.extend([
        EventBody::TurnItemUpdated(Box::new(TurnItem::CommandExecution(item))),
        EventBody::RunAttemptUpdated(Box::new(attempt)),
        EventBody::NodeUpdated(Box::new(root.clone())),
        EventBody::RunUpdated(Box::new(run.clone())),
    ]);
    for body in bodies {
        cx.emit(
            EventDraft::new(command.thread_id().clone(), now, body)
                .run(run.id.clone())
                .node(root.id.clone())
                .instance(run.provider_instance_id.clone()),
        );
    }
    // A later run's hold stays in place.
    if latest.as_ref() != Some(&run.id) {
        return Ok(());
    }
    for queued in &records.runs {
        if queued.status != RunStatus::Queued || queued.queue_held != Some(Some(true)) {
            continue;
        }
        let mut released = queued.clone();
        released.queue_held = Some(Some(false));
        let body = EventBody::RunUpdated(Box::new(released));
        cx.emit(
            EventDraft::new(command.thread_id().clone(), now, body)
                .run(queued.id.clone())
                .instance(queued.provider_instance_id.clone()),
        );
    }
    Ok(())
}
