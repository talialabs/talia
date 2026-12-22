//! `delegate_task`: what the agent asked for as a command, and the answer.

use serde_json::{Map, Value};
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2CommandDelegatedTaskRequest as Request,
    OrchestrationV2CommandDelegatedTaskRequestCompletionWake as Wake,
    OrchestrationV2CreationSource as Source, OrchestrationV2SubagentOrigin as Origin,
    TrimmedNonEmptyString,
};
use talia_kernel::RecordFilter;
use talia_model::*;
use talia_prims::js;
use tokio_util::sync::CancellationToken;

use super::arguments::{DelegateTask, Isolation, Mode};
use super::{Failure, ToolCaller, is_live, latest_active_run, modes, told};
use crate::Delegation;

/// Lists show titles on one line (`firstLineTitle`).
fn first_line(title: &str) -> Option<&str> {
    let mut lines = title
        .split(['\r', '\n', '\u{2028}', '\u{2029}'])
        .map(js::trim);
    lines.find(|line| !line.is_empty())
}

impl Delegation {
    pub(super) async fn delegate_task(
        &self,
        caller: &ToolCaller,
        arguments: Map<String, Value>,
    ) -> Result<Value, Failure> {
        let input = DelegateTask::read(arguments)?;
        let title = input.title.as_deref().and_then(first_line);
        let title: Option<TrimmedNonEmptyString> = title.and_then(|title| title.try_into().ok());
        let target = input.target()?;
        let sent = target.as_ref();
        if let Some(environment) = sent.and_then(|target| target.environment_id.as_ref())
            && **environment != *caller.environment_id
        {
            let why = format!(
                "This environment is not linked to {environment}. t3_environment_links lists the linked ones."
            );
            return Err(Failure::new("invalid_request", why));
        }

        let parent = self.caller_thread(caller).await?;
        let project = &parent.thread.project_id;
        if sent.is_some_and(|target| target.project_id.as_ref().is_some_and(|id| id != project)) {
            let why = "A local task runs in this thread's project. Omit target.projectId, or pass target.environmentId to run it in that environment's project.";
            return Err(Failure::new("invalid_request", why));
        }
        let run = match latest_active_run(&parent.runs) {
            Some(run) => Some(run.clone()),
            None => self.background_run(caller).await?,
        };
        let run = run.filter(|run| run.provider_instance_id == caller.instance_id);
        let Some((run_id, node_id)) = run.and_then(|run| Some((run.id, run.root_node_id?))) else {
            let why = "Delegated tasks require an active run owned by this MCP provider session.";
            return Err(Failure::new("parent_not_active", why));
        };

        let key = self.request_key(input.client_request_id.as_ref().map(ToString::to_string));
        let command_id = caller.command_id("delegate-task", &key)?;
        let receipt = self.services().sink.get().receipt(&command_id).await;
        let is_retry = receipt.is_ok_and(|receipt| receipt.is_some());
        let target = self
            .resolve_target(&parent.thread, target, is_retry)
            .await?;
        let instance = &target.selection.instance_id;
        let runtime_mode = modes::runtime_mode(
            parent.thread.runtime_mode,
            input.runtime_mode()?,
            instance,
            &target.runtime_modes,
        )?;
        let interaction_mode =
            modes::interaction_mode(parent.thread.interaction_mode, input.interaction_mode()?)?;
        if input.isolation == Some(Isolation::Worktree) && !is_retry {
            let why = "This server cannot prepare a separate checkout yet. Use isolation \"shared\" to work in the parent's folder.";
            return Err(Failure::new("invalid_request", why));
        }
        if !is_retry {
            self.require_enabled(project, instance)?;
        }
        let task = modes::task_prompt(&input.task, input.role.as_deref());
        let waits = input.mode == Some(Mode::Wait);
        let command = ClientCommand::DelegatedTaskRequest(Box::new(Request {
            r#type: Default::default(),
            created_by: Actor::Agent,
            creation_source: Source::Mcp,
            command_id,
            parent_thread_id: caller.thread_id.clone(),
            parent_run_id: run_id,
            parent_node_id: node_id,
            task: task
                .try_into()
                .map_err(|error: talia_contracts::BlankStringError| Failure::internal(error))?,
            title: title.map(Some),
            model_selection: target.selection,
            runtime_mode,
            interaction_mode,
            workspace_strategy: None,
            // A task its parent waits for is delivered by the answer, unless
            // the wait ends first.
            completion_wake: Some(Some(if waits {
                Wake::SettledOnly
            } else {
                Wake::Always
            })),
            created_at: None,
        }));

        // An agent that takes its call back must not leave the task without a
        // wake, so the rest does not end with the call.
        let gone = CancellationToken::new();
        let _guard = gone.clone().drop_guard();
        let (this, caller) = (self.clone(), caller.clone());
        let answer = tokio::spawn(async move {
            let done = this.send_whole(command).await.map_err(|error| {
                let why = told(&error);
                Failure::internal(format!("Unable to create delegated task: {why}"))
            })?;
            let task = done
                .events
                .iter()
                .find_map(|stored| match &stored.event.body {
                    EventBody::SubagentUpdated(task) if task.origin == Origin::AppOwned => {
                        Some(&task.id)
                    }
                    _ => None,
                });
            let Some(task_id) = task else {
                let why = "Delegated task command did not produce a task projection.";
                return Err(Failure::internal(why));
            };
            let read = match waits {
                true => {
                    let timeout = input.timeout_ms;
                    this.await_task(&caller, task_id, &key, timeout, &gone)
                        .await
                }
                false => this.read_task(&caller, task_id, false, true).await,
            };
            read.map(|read| read.answer)
        });
        answer
            .await
            .unwrap_or_else(|error| Err(Failure::internal(error)))
    }

    /// The run that a background subagent's tasks join: its thread's latest,
    /// which has ended (`backgroundSubagentRun`).
    async fn background_run(&self, caller: &ToolCaller) -> Result<Option<Run>, Failure> {
        let Some(shell) = self.shell(&caller.thread_id).await? else {
            return Ok(None);
        };
        let Some(latest) = shell.latest_run_id.clone() else {
            return Ok(None);
        };
        if shell.active_run_id.is_some() || !is_live(&shell, &caller.instance_id) {
            return Ok(None);
        }
        let filter = RecordFilter {
            run_ids: Some(vec![latest]),
            ..RecordFilter::default()
        };
        let read = self.thread(&caller.thread_id, &[RecordField::Runs], filter);
        Ok(read.await?.runs.into_iter().next())
    }
}
