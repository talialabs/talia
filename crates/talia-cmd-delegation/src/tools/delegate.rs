//! `delegate_task`: what the agent asked for as a command, and the answer.

use serde_json::{Map, Value};
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2CommandDelegatedTaskRequest as Request,
    OrchestrationV2CommandDelegatedTaskRequestCompletionWake as Wake,
    OrchestrationV2CreationSource as Source, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
    OrchestrationV2ThreadLaunchWorkspaceStrategyWorktree as NewWorktree,
    OrchestrationV2ThreadLaunchWorkspaceStrategyWorktreeRepositoriesItem as Repository,
    TrimmedNonEmptyString,
};
use talia_kernel::{AgentCaller, AgentToolFailure, RecordFilter, WorktreeRefusal};
use talia_model::*;
use talia_prims::js;
use tokio_util::sync::CancellationToken;

use super::arguments::{DelegateTask, Isolation, Mode};
use super::{command_id, internal, is_live, latest_active_run, modes, refusal, remote, told};
use crate::Delegation;
use crate::support::value;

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
        caller: &AgentCaller,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        let input = DelegateTask::read(arguments)?;
        let title = input.title.as_deref().and_then(first_line);
        let title: Option<TrimmedNonEmptyString> = title.and_then(|title| title.try_into().ok());
        let target = input.target()?;
        let sent = target.as_ref();
        let environment = sent.and_then(|target| target.environment_id.clone());
        if let Some(environment) = environment.filter(|id| **id != *caller.environment_id) {
            // As below: a thread that was launched there gets its record here.
            let gone = CancellationToken::new();
            let _guard = gone.clone().drop_guard();
            let (this, caller) = (self.clone(), caller.clone());
            let answer = tokio::spawn(async move {
                let target = target.unwrap_or_default();
                let request = remote::Request {
                    input: &input,
                    title: title.as_deref(),
                    target: &target,
                    environment: &environment,
                };
                this.delegate_there(&caller, request, &gone).await
            });
            return answer.await.map_err(internal)?;
        }

        let parent = self.caller_thread(caller).await?;
        let project = &parent.thread.project_id;
        if sent.is_some_and(|target| target.project_id.as_ref().is_some_and(|id| id != project)) {
            let why = "A local task runs in this thread's project. Omit target.projectId, or pass target.environmentId to run it in that environment's project.";
            return Err(refusal("invalid_request", why));
        }
        let run = match latest_active_run(&parent.runs) {
            Some(run) => Some(run.clone()),
            None => self.background_run(caller).await?,
        };
        let run = run.filter(|run| run.provider_instance_id == caller.instance_id);
        let Some((run_id, node_id)) = run.and_then(|run| Some((run.id, run.root_node_id?))) else {
            let why = "Delegated tasks require an active run owned by this MCP provider session.";
            return Err(refusal("parent_not_active", why));
        };

        let key = self.request_key(input.client_request_id.as_ref().map(ToString::to_string));
        let command_id = command_id(caller, "delegate-task", &key)?;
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
        let workspace_strategy = match input.isolation {
            Some(Isolation::Worktree) if !is_retry => {
                Some(self.own_worktree(&parent.thread).await?)
            }
            _ => None,
        };
        if !is_retry {
            self.require_enabled(project, instance)?;
        }
        let task = modes::task_prompt(&input.task, input.role.as_deref());
        let waits = input.mode == Some(Mode::Wait);
        let command = ClientCommand::DelegatedTaskRequest(Box::new(Request {
            r#type: Default::default(),
            created_by: Actor::Agent,
            creation_source: Source::Mcp,
            command_id: command_id.clone(),
            parent_thread_id: caller.thread_id.clone(),
            parent_run_id: run_id,
            parent_node_id: node_id,
            task: task
                .try_into()
                .map_err(|error: talia_contracts::BlankStringError| internal(error))?,
            title: title.map(Some),
            model_selection: target.selection,
            runtime_mode,
            interaction_mode,
            workspace_strategy: workspace_strategy.map(Some),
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
                internal(format!("Unable to create delegated task: {why}"))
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
                return Err(internal(why));
            };
            // Nobody else prepares the folder this commits the child's run for.
            let waiting = done
                .events
                .iter()
                .find_map(|stored| match &stored.event.body {
                    EventBody::RunCreated(run)
                        if run.thread_id != caller.thread_id
                            && value(&run.workspace_preparation).is_some() =>
                    {
                        Some(run)
                    }
                    _ => None,
                });
            if let (Some(run), Some(preparations)) = (waiting, this.services().preparations.get()) {
                let (thread, run) = (&run.thread_id, &run.id);
                preparations.prepare_run(&command_id, thread, run).await;
            }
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
        answer.await.unwrap_or_else(|error| Err(internal(error)))
    }

    /// The new worktree a child gets when the agent asks for one.
    async fn own_worktree(&self, parent: &Thread) -> Result<WorkspaceStrategy, AgentToolFailure> {
        let services = self.services();
        let (Some(worktrees), Some(_)) = (services.worktrees.get(), services.preparations.get())
        else {
            let why = "This server cannot prepare a separate checkout. Use isolation \"shared\" to work in the parent's folder.";
            return Err(refusal("invalid_request", why));
        };
        let (folder, branch) = (parent.worktree_path.as_deref(), parent.branch.as_deref());
        let refused = |refused: WorktreeRefusal| refusal("invalid_request", refused.message);
        let plain = worktrees.is_plain_folder(&parent.project_id).await;
        let base = worktrees.base_of_child(&parent.project_id, folder, branch);
        let base = { base.await }.map_err(refused)?;
        // The agent cannot name repositories, so it cannot choose them for its
        // child. A parent in a worktree of a repository keeps the launch
        // default: its saved selection may name untracked folders.
        let chosen = match plain || folder.is_none() {
            true => {
                let chosen = worktrees.child_repositories(&parent.project_id, folder);
                chosen.await.map_err(refused)?
            }
            false => None,
        };
        // At the project's folder these are every repository; a parent's task
        // folder holds ones that someone chose.
        let discovered_optional = (chosen.is_some() && folder.is_none()).then_some(Some(true));
        let repositories = match chosen {
            Some(paths) => {
                let each = paths.into_iter().map(|path| {
                    path.try_into()
                        .map(|path| Repository { path })
                        .map_err(|error: talia_contracts::BlankStringError| internal(error))
                });
                Some(Some(each.collect::<Result<Vec<_>, _>>()?))
            }
            None => None,
        };
        Ok(WorkspaceStrategy::Worktree(NewWorktree {
            r#type: Default::default(),
            base_ref: base
                .try_into()
                .map_err(|error: talia_contracts::BlankStringError| internal(error))?,
            branch: None,
            start_from_origin: (!plain).then_some(Some(false)),
            repositories,
            discovered_optional,
        }))
    }

    /// The run that a background subagent's tasks join: its thread's latest,
    /// which has ended (`backgroundSubagentRun`).
    async fn background_run(&self, caller: &AgentCaller) -> Result<Option<Run>, AgentToolFailure> {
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
