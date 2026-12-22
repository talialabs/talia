//! `delegate_task` to a linked environment (`peer/RemoteDelegation.ts`,
//! `delegate`), and the state of such a task. The child is an ordinary thread
//! there, launched with that environment's own tools; `talia-peers` follows it.

use futures_util::future::OptionFuture;
use serde_json::{Map, Value, json};
use talia_contracts::{
    AuthMcpClientAccess as Access, EnvironmentId, OrchestrationV2RemoteTaskChild as RemoteChild,
    ProviderOptionSelection as Selection,
};
use talia_kernel::{
    AgentCaller, AgentToolFailure, DispatchOptions, LinkedCall, LinkedEnvironments, RecordFilter,
    RemoteTasks, may_use_links,
};
use talia_model::*;
use talia_rules as rules;
use tokio_util::sync::CancellationToken;

use super::arguments::{DelegateTask, Isolation, Mode, Target};
use super::status::{Status, TaskRead};
use super::{command_id, internal, latest_active_run, modes, provider, refusal};
use crate::Delegation;
use crate::plan::delivery_state;
use crate::support::value;

type Delivery = talia_contracts::OrchestrationV2DelegatedCompletionTaskDeliveryState;

const NO_WORKTREES_THERE: &str = "This linked environment does not yet support isolation \"worktree\" on delegate_task. Update the peer, omit isolation, or use t3_thread_launch with environmentId and an explicit workspaceStrategy.baseRef.";

/// Projects there that one page has.
const PAGE: u64 = 100;

fn orchestration_error(message: &str) -> AgentToolFailure {
    refusal("orchestration_error", message)
}

/// Calls the tools of one linked environment for a thread here.
struct There<'a> {
    linked: &'a dyn LinkedEnvironments,
    caller: &'a AgentCaller,
    parent: &'a Thread,
    environment: &'a str,
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn rows<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    let rows = value.get(key).and_then(Value::as_array);
    rows.map_or(&[], Vec::as_slice)
}

impl There<'_> {
    async fn call(&self, tool: &str, arguments: Value) -> Result<Value, AgentToolFailure> {
        may_use_links(self.parent)?;
        let arguments = match arguments {
            Value::Object(arguments) => arguments,
            _ => Map::new(),
        };
        let call = LinkedCall {
            environment_id: self.environment.to_owned(),
            tool: tool.to_owned(),
            arguments,
            runtime_mode: self.parent.runtime_mode,
            interaction_mode: self.parent.interaction_mode,
            sender: Some(json!({
                "environmentId": self.caller.environment_id,
                "threadId": self.parent.id,
                "title": self.parent.title,
            })),
            request_namespace: self.caller.request_namespace.clone(),
            follower: None,
        };
        self.linked.call(call).await
    }

    /// The instance there of the driver that was named, first the one the caller
    /// runs on.
    async fn instance(
        &self,
        driver: &str,
        named: Option<&ProviderInstanceId>,
    ) -> Result<ProviderInstanceId, AgentToolFailure> {
        let offered = self.call("orchestrator_capabilities", json!({})).await?;
        let offered = rows(&offered, "providers");
        let is = |row: &Value, id: &ProviderInstanceId| row["providerInstanceId"] == id.as_str();
        if let Some(named) = named {
            let found = offered.iter().find(|row| is(row, named));
            return match found.and_then(|row| row["driverKind"].as_str()) {
                Some(other) if other != driver => Err(refusal(
                    "invalid_request",
                    format!("Provider instance {named} there uses driver {other}, not {driver}."),
                )),
                _ => Ok(named.clone()),
            };
        }
        let runs = |row: &&Value| row["driverKind"] == driver && row["canRunChildTask"] == true;
        let own = &self.parent.model_selection.instance_id;
        let runs: Vec<&Value> = offered.iter().filter(runs).collect();
        let chosen = runs.iter().find(|row| is(row, own)).or(runs.first());
        let chosen = chosen.and_then(|row| text(row, "providerInstanceId"));
        let chosen = chosen.ok_or_else(|| {
            refusal(
                "provider_unavailable",
                format!(
                    "No instance of driver {driver} there can run a child task. orchestrator_capabilities with this environmentId lists its providers."
                ),
            )
        })?;
        ProviderInstanceId::new(chosen).map_err(internal)
    }

    /// The project there with the repository of this one.
    async fn project(&self, key: Option<String>) -> Result<String, AgentToolFailure> {
        let Some(key) = key else {
            let why =
                "Pass target.projectId: this thread's project has no repository to match there.";
            return Err(refusal("target_required", why));
        };
        let mut matches: Vec<(String, String)> = Vec::new();
        let mut cursor = Some(0);
        while let Some(from) = cursor {
            let page = json!({ "cursor": from, "limit": PAGE });
            let page = self.call("t3_project_list", page).await?;
            for project in rows(&page, "projects") {
                if project["repositoryIdentity"]["canonicalKey"] == key.as_str() {
                    let field = |key| text(project, key).unwrap_or_default();
                    matches.push((field("id"), field("title")));
                }
            }
            // A page that does not go on would be asked for again without end.
            cursor = page["nextCursor"].as_u64().filter(|next| *next > from);
        }
        let why = match &matches[..] {
            [(id, _)] => return Ok(id.clone()),
            [] => format!(
                "No project there has this repository ({key}). Pass target.projectId; t3_project_list with this environmentId lists them. To bring the repository there, use t3_project_clone and then t3_project_create with this environmentId."
            ),
            _ => {
                let named = { matches.iter() }.map(|(id, title)| format!("{title} ({id})"));
                let named: Vec<String> = named.collect();
                format!(
                    "Several projects there have this repository: {}. Pass target.projectId.",
                    named.join(", ")
                )
            }
        };
        Err(refusal("invalid_request", why))
    }
}

/// A task for another environment, as the tool was asked for it.
pub(super) struct Request<'a> {
    pub input: &'a DelegateTask,
    pub title: Option<&'a str>,
    pub target: &'a Target,
    pub environment: &'a str,
}

/// What a launch there answered.
struct Launched {
    thread_id: ThreadId,
    run_id: Option<RunId>,
    selection: ModelSelection,
}

impl Launched {
    fn read(answer: &Value) -> Result<Self, AgentToolFailure> {
        let field = |key: &str| answer.get(key).cloned().unwrap_or_default();
        Ok(Self {
            thread_id: serde_json::from_value(field("threadId")).map_err(internal)?,
            run_id: serde_json::from_value(field("runId")).map_err(internal)?,
            selection: serde_json::from_value(field("modelSelection")).map_err(internal)?,
        })
    }
}

fn not_linked(environment: &str) -> AgentToolFailure {
    refusal(
        "invalid_request",
        format!(
            "This environment is not linked to {environment}. t3_environment_links lists the linked ones."
        ),
    )
}

impl Delegation {
    /// `gone` tells that the agent gave its call up.
    pub(super) async fn delegate_there(
        &self,
        caller: &AgentCaller,
        request: Request<'_>,
        gone: &CancellationToken,
    ) -> Result<Value, AgentToolFailure> {
        let Request {
            input,
            title,
            target,
            environment,
        } = request;
        let services = self.services();
        let (Some(linked), Some(tasks)) = (services.linked.get(), services.remote_tasks.get())
        else {
            return Err(not_linked(environment));
        };
        let parent = self.caller_thread(caller).await.map_err(|error| {
            tracing::warn!(%error, "could not read the thread that delegates");
            refusal("thread_not_found", "The calling thread was not found.")
        })?;
        let run = latest_active_run(&parent.runs)
            .filter(|run| run.provider_instance_id == caller.instance_id)
            .and_then(|run| Some((run.id.clone(), run.root_node_id.clone()?)));
        let Some((run_id, node_id)) = run else {
            let why = "Delegated tasks require an active run owned by this MCP provider session.";
            return Err(refusal("parent_not_active", why));
        };
        let parent = &parent.thread;
        let there = There {
            linked: linked.as_ref(),
            caller,
            parent,
            environment,
        };
        let selection = self.selection_there(&there, target).await?;
        // The modes asked for are checked here. Without any, the other side takes
        // the caller's, capped by the link, so a narrow link still takes a task.
        let instance = &selection.instance_id;
        let runtime_mode = input
            .runtime_mode()?
            .map(|mode| modes::runtime_mode(parent.runtime_mode, Some(mode), instance, &[]));
        let interaction_mode = input
            .interaction_mode()?
            .map(|mode| modes::interaction_mode(parent.interaction_mode, Some(mode)));
        let (runtime_mode, interaction_mode) =
            (runtime_mode.transpose()?, interaction_mode.transpose()?);
        let project = match &target.project_id {
            Some(project) => project.to_string(),
            None => there.project(self.repository_of(parent).await).await?,
        };

        // One key for the launch there and the record here, so that a retry finds
        // both.
        let key = self.request_key(input.client_request_id.as_ref().map(ToString::to_string));
        let task = modes::task_prompt(&input.task, input.role.as_deref());
        let shown = title.unwrap_or(&parent.title);
        let own_checkout = input.isolation == Some(Isolation::Worktree);
        let mut launch = json!({
            "projectId": project,
            "title": shown,
            "modelSelection": selection,
            "workspaceStrategy": if own_checkout {
                json!({ "type": "worktree", "startFromOrigin": true })
            } else {
                // Named, or the other side's own default for new threads applies.
                json!({ "type": "root" })
            },
            "message": task,
            "clientRequestId": format!("delegate:{}:{key}", caller.thread_id),
            "delegatedFrom": {
                "environmentId": caller.environment_id,
                "threadId": parent.id,
                "title": parent.title,
            },
        });
        if let Some(mode) = runtime_mode {
            launch["runtimeMode"] = json!(mode);
        }
        if let Some(mode) = interaction_mode {
            launch["interactionMode"] = json!(mode);
        }
        let launched = there.call("t3_thread_launch", launch).await;
        let launched = launched.map_err(|refused| {
            let is_old = own_checkout
                && refused.code == "invalid_request"
                && refused.message.contains("baseRef");
            if is_old {
                refusal("invalid_request", NO_WORKTREES_THERE)
            } else {
                refused
            }
        })?;
        let launched = Launched::read(&launched)?;
        let link = linked.find(environment).await.ok().flatten();
        let child = RemoteChild {
            environment_id: EnvironmentId::new(environment).map_err(internal)?,
            thread_id: launched.thread_id.clone(),
            label: link.map_or_else(|| environment.to_owned(), |link| link.label),
            title: Some(Some(shown.to_owned())),
            run_id: launched.run_id.map(Some),
            stopped_there: None,
            stop_count: None,
        };
        let waits = input.mode == Some(Mode::Wait);
        let command = InternalCommand::DelegatedTaskRemoteRequest {
            command_id: command_id(caller, "remote-delegate", &key)?,
            parent_thread_id: caller.thread_id.clone(),
            parent_run_id: run_id,
            parent_node_id: node_id,
            task: task.try_into().map_err(blank)?,
            title: title.map(TryInto::try_into).transpose().map_err(blank)?,
            // The driver runs there; here it is only a label.
            driver: ProviderDriverKind::new("remote").map_err(internal)?,
            model_selection: launched.selection,
            remote_child: Box::new(child.clone()),
            completion_wake: Some(if waits { "settled_only" } else { "always" }.to_owned()),
            queued: None,
        };
        let task_id = self
            .record_there(caller, tasks.as_ref(), command, &child)
            .await?;
        tasks.follow(&caller.thread_id, &task_id);
        let read = if waits {
            let timeout = input.timeout_ms;
            self.await_task(caller, &task_id, task_id.as_str(), timeout, gone)
                .await
        } else {
            self.read_task(caller, &task_id, false, true).await
        };
        Ok(read?.answer)
    }

    /// The provider and model inherit as they do for a task here. Another
    /// provider there has no model to inherit, so the caller names one.
    async fn selection_there(
        &self,
        there: &There<'_>,
        target: &Target,
    ) -> Result<ModelSelection, AgentToolFailure> {
        let inherited = &there.parent.model_selection;
        let named = target.provider_instance_id.as_ref();
        let instance = match &target.driver_kind {
            None => named.unwrap_or(&inherited.instance_id).clone(),
            Some(driver) => there.instance(driver.as_str(), named).await?,
        };
        let is_own = instance == inherited.instance_id;
        let model = target.model.clone();
        let model = model.or_else(|| is_own.then(|| inherited.model.clone()));
        let Some(model) = model else {
            let why = "Pass target.model from orchestrator_capabilities with this environmentId.";
            return Err(refusal("target_required", why));
        };
        let options = match target.options()? {
            Some(options) => Some(options),
            None if is_own && model == inherited.model => {
                self.inherited_options(there, &instance).await
            }
            None => None,
        };
        Ok(ModelSelection {
            options: options.map(Into::into),
            instance_id: instance,
            model,
        })
    }

    /// Only full access may pick an agent's own mode there, and the other side
    /// cannot see that the caller already runs in one. Below that the task starts
    /// in the agent's default.
    async fn inherited_options(
        &self,
        there: &There<'_>,
        instance: &ProviderInstanceId,
    ) -> Option<Vec<Selection>> {
        let options = there.parent.model_selection.options.as_deref()?.to_vec();
        if there.parent.runtime_mode == RuntimeMode::FullAccess {
            let link = there.linked.find(there.environment).await;
            if link
                .ok()
                .flatten()
                .is_some_and(|link| link.access == Access::FullAccess)
            {
                return Some(options);
            }
        }
        let providers = self.services().providers.get();
        let providers = providers.map(|providers| providers.current());
        let descriptors: Vec<_> = { providers.iter().flat_map(|all| all.iter()) }
            .find(|provider| provider.instance_id == *instance)
            .into_iter()
            .flat_map(|provider| &provider.models)
            .filter_map(provider::options)
            .flatten()
            .cloned()
            .collect();
        Some(modes::without_agent_mode(options, &descriptors))
    }

    async fn repository_of(&self, parent: &Thread) -> Option<String> {
        let projects = self.services().projects.get()?;
        let root = projects.workspace_root(&parent.project_id).await.ok()??;
        projects.repository_key(&root).await
    }

    /// Records the task of a thread that runs there. If that fails nothing here
    /// would follow the thread, so it is stopped.
    async fn record_there(
        &self,
        caller: &AgentCaller,
        tasks: &dyn RemoteTasks,
        command: InternalCommand,
        child: &RemoteChild,
    ) -> Result<NodeId, AgentToolFailure> {
        let dispatcher = self.services().dispatcher.get();
        let sent = dispatcher.dispatch(command.into(), DispatchOptions::default());
        let sent = match sent.await {
            Ok(sent) => sent,
            Err(error) => {
                tracing::warn!(thread_id = %caller.thread_id, %error, "a task was not recorded");
                tasks.abandon(&caller.thread_id, child).await;
                return Err(orchestration_error("Unable to record the delegated task."));
            }
        };
        let stored = sent
            .events
            .iter()
            .find_map(|stored| match &stored.event.body {
                EventBody::SubagentUpdated(task) => Some(task.id.clone()),
                _ => None,
            });
        if let Some(task) = stored {
            return Ok(task);
        }
        // A repeated request recorded the task the first time.
        let fields = [RecordField::Subagents];
        let recorded = self.thread(&caller.thread_id, &fields, RecordFilter::default());
        let recorded = recorded.await.map(|parent| parent.subagents);
        let is_child = |task: &Subagent| {
            value(&task.remote_child).is_some_and(|it| it.thread_id == child.thread_id)
        };
        let task = recorded.unwrap_or_default().into_iter().find(is_child);
        let task = task.map(|task| task.id);
        task.ok_or_else(|| orchestration_error("The delegated task was not recorded."))
    }

    /// A task there as it stands here: its follower writes how it ended
    /// (`readRemoteTask`).
    pub(super) async fn read_there(
        &self,
        caller: &AgentCaller,
        task: &Subagent,
        timed_out: bool,
        acknowledge: bool,
    ) -> Result<TaskRead, AgentToolFailure> {
        use talia_contracts::OrchestrationV2SubagentStatus as TaskStatus;
        let status = match (&task.result, task.status) {
            (None, _) => {
                let tasks = self.services().remote_tasks.get();
                let status = OptionFuture::from(tasks.map(|tasks| tasks.run_status(caller, task)));
                match status.await.flatten().as_deref() {
                    Some("starting") => Status::Starting,
                    _ => Status::Running,
                }
            }
            (_, TaskStatus::Failed) => Status::Failed,
            (_, TaskStatus::Cancelled) => Status::Cancelled,
            (_, TaskStatus::Interrupted) => Status::Interrupted,
            _ => Status::Completed,
        };
        let ended = status.is_terminal();
        let shares = value(&task.completion_delivery)
            .is_some_and(|delivery| value(&delivery.shared_remote_result).is_some());
        let is_told = match delivery_state(task) {
            Some(Delivery::Acknowledged) => true,
            Some(Delivery::Disposed) => !shares,
            _ => false,
        };
        if acknowledge && ended && !is_told {
            self.acknowledge(caller, &task.id).await?;
        }
        let there = value(&task.remote_child);
        let link = there.map(|there| {
            let title = value(&there.title).map_or("", String::as_str);
            rules::format_thread_link(
                there.environment_id.as_str(),
                there.thread_id.as_str(),
                title,
            )
        });
        let selection = value(&task.model_selection);
        let options = selection.and_then(|selection| selection.options.as_deref());
        Ok(TaskRead {
            status,
            child_thread_id: None,
            ends_wait: ended,
            answer: json!({
                "taskId": task.id,
                "childThreadId": null,
                "remoteChild": there.map(|there| json!({
                    "environmentId": there.environment_id,
                    "threadId": there.thread_id,
                    "label": there.label,
                })),
                "link": link,
                "childRunId": null,
                "childNodeId": task.id,
                "status": status.as_str(),
                "workState": if ended { "result_available" } else { "working" },
                "hasPendingChildRuns": false,
                "latestTerminalRunId": null,
                "latestTerminalStatus": ended.then(|| status.as_str()),
                "latestTerminalSummary": null,
                "latestTerminalResultContextTransferId": null,
                "providerInstanceId": task.provider_instance_id,
                "model": task.model,
                "executedModel": value(&task.executed_model),
                "options": options.map_or(&[][..], |options| options),
                "summary": task.result,
                "resultContextTransferId": null,
                // They are answered in the environment it runs in.
                "hasPendingQuestion": false,
                "pendingApproval": null,
                "waitTimedOut": timed_out,
            }),
        })
    }
}

fn blank(error: talia_contracts::BlankStringError) -> AgentToolFailure {
    internal(error)
}
