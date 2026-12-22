//! The tasks agents here gave to threads in linked environments
//! (`peer/RemoteDelegation.ts`). `delegate_task` launches the thread there and
//! records the task here (`talia-cmd-delegation`). This follows it: it completes
//! the task when the thread there ends, brings its questions to the agent, and
//! stops it there when the task ended here first.

mod follow;
mod questions;
mod reply;

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use follow::Followed;
use serde_json::{Map, Value, json};
use talia_app::{Environment, Need};
use talia_kernel::{
    AgentCaller, AgentToolFailure, Dispatched, Dispatcher, Env, EventSink, Follower, KeyedLocks,
    LinkedCall, LinkedEnvironments, Reactor, Reads, RecordFilter, RemoteTasks, may_use_links,
};
use talia_model::*;
use talia_prims::js::encode_uri_component;
use talia_rules::follow_up_owner_run;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

use crate::calls::client::failure;

type RemoteChild = talia_contracts::OrchestrationV2RemoteTaskChild;

/// Runs of a thread there that one look at it asks for.
const RUNS: u64 = 50;

/// `encodeURIComponent`. An id with half an emoji stays as it is.
fn encoded(id: &str) -> String {
    encode_uri_component(id).unwrap_or_else(|_| id.to_owned())
}

fn present<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref()?.as_ref()
}

/// Why a step of this did not work.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Failed {
    /// The linked environment, or the way to it.
    #[error("{}", .0.message)]
    There(AgentToolFailure),
    /// This server's own records.
    #[error("{0}")]
    Here(String),
}

impl From<AgentToolFailure> for Failed {
    fn from(refused: AgentToolFailure) -> Self {
        Self::There(refused)
    }
}

fn here(error: impl std::fmt::Display) -> Failed {
    Failed::Here(error.to_string())
}

/// What this needs from the rest of the server.
#[derive(Clone)]
pub struct TaskServices {
    pub env: Need<Env>,
    pub environment: Need<dyn Environment>,
    pub reads: Need<dyn Reads>,
    pub sink: Need<dyn EventSink>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub linked: Need<dyn LinkedEnvironments>,
}

/// See the module. Cheap to clone.
#[derive(Clone)]
pub struct Tasks(Arc<Inner>);

struct Inner {
    services: TaskServices,
    environment_id: OnceCell<String>,
    followed: Followed,
    /// One answer can be the result of several tasks. Whoever reads it first
    /// keeps the others out until it is stored.
    answers: KeyedLocks<String>,
    /// Ends the followers with the server.
    stop: OnceLock<CancellationToken>,
}

/// Who calls: the parent of the task, for all that concerns it. Its request ids
/// have one namespace, so a stop sent again after a restart counts once there.
struct Parent<'a>(&'a ThreadId);

impl Tasks {
    pub fn new(services: TaskServices) -> Self {
        Self(Arc::new(Inner {
            services,
            environment_id: OnceCell::new(),
            followed: Followed::default(),
            answers: KeyedLocks::default(),
            stop: OnceLock::new(),
        }))
    }

    fn services(&self) -> &TaskServices {
        &self.0.services
    }

    fn uuid(&self) -> String {
        self.services().env.get().uuids.v4()
    }

    async fn environment_id(&self) -> Result<&str, AgentToolFailure> {
        let environment = self.services().environment.get();
        let read = self.0.environment_id.get_or_try_init(|| async {
            let descriptor = environment.descriptor().await;
            let descriptor =
                descriptor.map_err(|error| failure("orchestration_error", error.to_string()))?;
            let id = descriptor["environmentId"].as_str().unwrap_or_default();
            Ok(id.to_owned())
        });
        read.await.map(String::as_str)
    }

    /// Calls a tool of the environment the task runs in, as the parent.
    async fn call(
        &self,
        parent: &Parent<'_>,
        remote: &RemoteChild,
        tool: &str,
        arguments: Value,
        question_cursor: Option<String>,
    ) -> Result<Value, AgentToolFailure> {
        let services = self.services();
        let thread = services.reads.get().find_thread(parent.0).await;
        let thread = thread.map_err(|error| failure("orchestration_error", error.to_string()))?;
        let Some(thread) = thread.filter(|thread| thread.deleted_at.is_none()) else {
            let why = "The calling thread was not found.";
            return Err(failure("thread_not_found", why));
        };
        may_use_links(&thread)?;
        let arguments = match arguments {
            Value::Object(arguments) => arguments,
            _ => Map::new(),
        };
        let call = LinkedCall {
            environment_id: remote.environment_id.to_string(),
            tool: tool.to_owned(),
            arguments,
            runtime_mode: thread.runtime_mode,
            interaction_mode: thread.interaction_mode,
            sender: Some(json!({
                "environmentId": self.environment_id().await?,
                "threadId": thread.id,
                "title": thread.title,
            })),
            request_namespace: format!("remote-task:{}", parent.0),
            follower: Some(Follower { question_cursor }),
        };
        services.linked.get().call(call).await
    }

    /// Runs to its end when whoever asked leaves.
    async fn dispatch(&self, command: Value) -> Result<Dispatched, Failed> {
        let internal = command["type"].as_str().is_some_and(is_internal);
        let command = if internal {
            Command::from(serde_json::from_value::<InternalCommand>(command).map_err(here)?)
        } else {
            Command::from(serde_json::from_value::<ClientCommand>(command).map_err(here)?)
        };
        let dispatcher = self.services().dispatcher.get().clone();
        let sent =
            tokio::spawn(async move { dispatcher.dispatch(command, Default::default()).await });
        sent.await.map_err(here)?.map_err(here)
    }

    /// One follower waits for hours, so it reads its own task, never the whole
    /// list of the parent.
    async fn task(
        &self,
        parent: &ThreadId,
        task: &NodeId,
    ) -> Result<(Thread, Option<Subagent>), Failed> {
        let filter = RecordFilter {
            subagent_ids: Some(vec![task.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.services().reads.get();
        let read = reads.thread_records(parent, &[RecordField::Subagents], filter);
        let mut read = read.await.map_err(here)?;
        read.subagents.retain(|found| found.id == *task);
        Ok((read.thread, read.subagents.pop()))
    }

    /// Completes a task here. Every attempt is its own command, so one that
    /// failed never blocks the next. A refusal is fine when the task has its
    /// result already.
    async fn complete(&self, ended: Ended<'_>) -> Result<(), Failed> {
        let Ended { parent, task, .. } = ended;
        let mut command = json!({
            "type": "delegated_task.remote.complete",
            "commandId": format!("command:remote-task-complete:{task}:{}", self.uuid()),
            "parentThreadId": parent,
            "taskId": task,
            "status": ended.status,
            "result": ended.result,
        });
        if let Some(stopped) = ended.stopped_there {
            command["stoppedThere"] = json!(stopped);
        }
        if let Some(count) = ended.stop_count {
            command["stopCount"] = json!(count);
        }
        if let Some((run, model)) = ended.answer {
            command["remoteResultRunId"] = json!(run);
            if let Some(model) = model {
                command["executedModel"] = json!(model);
            }
        }
        let Err(refused) = self.dispatch(command).await else {
            return Ok(());
        };
        let (_, stored) = self.task(parent, task).await?;
        match stored.is_some_and(|task| task.result.is_some()) {
            true => Ok(()),
            false => Err(refused),
        }
    }

    /// Stops the thread there as its Stop button does. `key` names the stop,
    /// which counts there once however often it is sent.
    async fn stop_thread(
        &self,
        parent: &Parent<'_>,
        remote: &RemoteChild,
        key: &str,
        reason: Option<&str>,
    ) -> Result<(), AgentToolFailure> {
        self.interrupt(parent, remote, "stop", json!(true), key, reason)
            .await
    }

    async fn interrupt(
        &self,
        parent: &Parent<'_>,
        remote: &RemoteChild,
        what: &str,
        which: Value,
        key: &str,
        reason: Option<&str>,
    ) -> Result<(), AgentToolFailure> {
        let mut arguments = json!({
            "threadId": remote.thread_id,
            "clientRequestId": format!("{key}:{}", remote.thread_id),
        });
        arguments[what] = which;
        if let Some(reason) = reason {
            arguments["reason"] = json!(reason);
        }
        let tool = "t3_thread_interrupt";
        let sent = self.call(parent, remote, tool, arguments, None).await;
        sent.map(drop)
    }

    /// The newest runs there, for their status alone.
    async fn recent_runs(
        &self,
        parent: &Parent<'_>,
        remote: &RemoteChild,
    ) -> Result<Value, AgentToolFailure> {
        let arguments = json!({ "threadId": remote.thread_id, "limit": 1, "runLimit": RUNS });
        self.call(parent, remote, "t3_thread_read", arguments, None)
            .await
    }

    /// Stops the task there. A follow-up that still waits in the queue there
    /// shares the thread with other runs, so only its run is cancelled, as is
    /// one that is too old to be listed and is not the active one. A status that
    /// cannot be read fails this, rather than stopping the whole thread.
    async fn stop_task(
        &self,
        parent: &Parent<'_>,
        remote: &RemoteChild,
        key: &str,
        reason: Option<&str>,
    ) -> Result<(), AgentToolFailure> {
        let Some(run) = present(&remote.run_id) else {
            return self.stop_thread(parent, remote, key, reason).await;
        };
        let read = self.recent_runs(parent, remote).await?;
        let is_alone = match run_status(&read, run) {
            Some(status) => status == "queued",
            None => read["thread"]["activeRunId"] != run.as_str(),
        };
        if !is_alone {
            return self.stop_thread(parent, remote, key, reason).await;
        }
        self.interrupt(parent, remote, "runId", json!(run), key, reason)
            .await
    }

    /// Follows the tasks that a restart left open, until `stop`.
    pub async fn start(&self, stop: CancellationToken) {
        let _ = self.0.stop.set(stop);
        if let Err(error) = self.recover().await {
            tracing::warn!(%error, "the tasks in linked environments are not followed");
        }
    }
}

/// How a task ended.
struct Ended<'a> {
    parent: &'a ThreadId,
    task: &'a NodeId,
    status: &'static str,
    result: &'a str,
    /// `ran-out` or `stopped`: nothing is left to stop there.
    stopped_there: Option<&'static str>,
    stop_count: Option<u64>,
    /// The run there that gave the result, and the model it ran on.
    answer: Option<(&'a str, Option<&'a str>)>,
}

fn is_internal(kind: &str) -> bool {
    kind.starts_with("delegated_task.remote.")
}

fn run_status<'a>(read: &'a Value, run: &RunId) -> Option<&'a str> {
    let runs = read["recentRuns"].as_array()?;
    let run = runs.iter().find(|row| row["runId"] == run.as_str())?;
    run["status"].as_str()
}

/// `terminalStatus`: whatever else ended it cancelled it.
fn terminal_status(status: &str) -> &'static str {
    match status {
        "completed" => "completed",
        "failed" => "failed",
        "interrupted" => "interrupted",
        _ => "cancelled",
    }
}

fn stop_count(remote: &RemoteChild) -> Option<u64> {
    let count = serde_json::to_value(present(&remote.stop_count)?);
    count.ok()?.as_u64()
}

#[async_trait]
impl Reactor for Tasks {
    fn name(&self) -> &'static str {
        "remote-tasks"
    }

    /// The follower of a finished task has ended, so a Stop here that owes its
    /// thread there a stop starts it again.
    fn wants(&self, event: &StoredEvent) -> bool {
        let EventBody::SubagentUpdated(task) = &event.event.body else {
            return false;
        };
        let remote = present(&task.remote_child);
        remote.is_some_and(|remote| remote.stopped_there == Some(Some(false)))
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), talia_kernel::Cause> {
        if let EventBody::SubagentUpdated(task) = &event.event.body {
            self.follow(&event.event.thread_id, &task.id);
        }
        Ok(())
    }
}

#[async_trait]
impl RemoteTasks for Tasks {
    fn follow(&self, parent: &ThreadId, task: &NodeId) {
        self.follow_one(parent, task, Vec::new());
    }

    async fn abandon(&self, parent: &ThreadId, child: &RemoteChild) {
        let stopped = self.stop_thread(&Parent(parent), child, "stop", None).await;
        if let Err(refused) = stopped {
            let why = refused.message;
            tracing::warn!(%parent, %why, "a thread nobody follows may still run in a linked environment");
        }
    }

    async fn follow_up(
        &self,
        thread_id: &ThreadId,
        environment_id: &str,
        arguments: &Map<String, Value>,
        sent: Value,
    ) -> Result<Value, AgentToolFailure> {
        // A steer joins a run that is some task's already, or nobody's.
        let is_queued = sent["delivery"] == "queued";
        if !is_queued && sent["delivery"] != "started" {
            return Ok(sent);
        }
        let reads = self.services().reads.get();
        let fields = [RecordField::Runs, RecordField::Subagents];
        let parent = reads.thread_records(thread_id, &fields, RecordFilter::default());
        let Ok(parent) = parent.await else {
            return Ok(sent);
        };
        let there = |task: &&Subagent| {
            present(&task.remote_child).is_some_and(|remote| {
                *remote.environment_id == *environment_id
                    && sent["threadId"] == remote.thread_id.as_str()
            })
        };
        let finished = { parent.subagents.iter() }
            .filter(there)
            .find(|task| task.result.is_some());
        // Bound as a follow-up here is: the run of a caller that works in the
        // background may have ended.
        let owner = follow_up_owner_run(&parent.runs);
        let owner = owner.and_then(|run| Some((&run.id, run.root_node_id.as_ref()?)));
        let task = finished
            .and_then(|task| Some((task, present(&task.remote_child)?, task.model.as_ref()?)));
        let (Some((task, remote, model)), Some((run, node))) = (task, owner) else {
            return Ok(sent);
        };
        // The message has the send's id there, so a retry that reached the same
        // send is recorded once.
        let ids = [
            thread_id.as_str(),
            environment_id,
            sent["messageId"].as_str().unwrap_or_default(),
        ];
        let ids = ids.map(encoded).join(":");
        let mut command = json!({
            "type": "delegated_task.remote.request",
            "commandId": format!("command:remote-followup:{ids}"),
            "parentThreadId": thread_id,
            "parentRunId": run,
            "parentNodeId": node,
            "task": arguments.get("message"),
            "driver": task.driver,
            "modelSelection": { "instanceId": task.provider_instance_id, "model": model },
            "remoteChild": {
                "environmentId": environment_id,
                "threadId": sent["threadId"],
                "label": remote.label,
                "runId": sent["runId"],
            },
            "completionWake": "always",
        });
        if let Some(title) = &task.title {
            command["title"] = json!(title);
        }
        if is_queued {
            command["queued"] = json!(true);
        }
        let recorded = self.dispatch(command).await.map_err(|error| {
            tracing::warn!(parent = %thread_id, %error, "a follow-up was not recorded");
            let why = match arguments.get("clientRequestId") {
                None => {
                    "The message was sent, but its task was not recorded; read the thread for its answer instead of sending it again."
                }
                Some(_) => {
                    "The message was sent, but its task was not recorded; send it again with the same clientRequestId to record it."
                }
            };
            failure("orchestration_error", why)
        })?;
        let stored = recorded.events.iter().find_map(|stored| {
            let EventBody::SubagentUpdated(task) = &stored.event.body else {
                return None;
            };
            Some(task.id.clone())
        });
        let task_id = match stored {
            Some(id) => Some(id),
            // A repeated request recorded the task the first time.
            None => {
                let fields = [RecordField::Subagents];
                let read = reads.thread_records(thread_id, &fields, RecordFilter::default());
                let tasks = read.await.map(|read| read.subagents).unwrap_or_default();
                let is_it = |task: &&Subagent| {
                    let run = present(&task.remote_child).and_then(|it| present(&it.run_id));
                    there(task) && run.is_some_and(|run| sent["runId"] == run.as_str())
                };
                tasks.iter().find(is_it).map(|task| task.id.clone())
            }
        };
        let mut sent = sent;
        if let Some(task_id) = task_id {
            self.follow(thread_id, &task_id);
            sent["taskId"] = json!(task_id);
        }
        Ok(sent)
    }

    async fn cancel(
        &self,
        caller: &AgentCaller,
        task: &Subagent,
        reason: Option<&str>,
        client_request_id: Option<&str>,
    ) -> Result<Value, AgentToolFailure> {
        let Some(remote) = present(&task.remote_child) else {
            let why = format!("Delegated task {} is not remote.", task.id);
            return Err(failure("task_not_found", why));
        };
        let there = Parent(&caller.thread_id);
        // A later cancel stops what started there since; a retry of this one
        // stops nothing new.
        let request = client_request_id.map_or_else(|| self.uuid(), str::to_owned);
        let key = format!("cancel:{}:{request}", encoded(&caller.request_namespace));
        let ended = |status, result, stopped_there| Ended {
            parent: &task.thread_id,
            task: &task.id,
            status,
            result,
            stopped_there,
            stop_count: stop_count(remote),
            answer: None,
        };
        if let Some(result) = &task.result {
            // The result stands whether or not the stop gets there.
            let status = terminal_status(task.status.as_str());
            let stopped = async {
                self.stop_thread(&there, remote, &key, reason).await?;
                self.complete(ended(status, result, Some("stopped"))).await
            };
            if let Err(error) = stopped.await {
                tracing::warn!(task = %task.id, %error, "a finished task was not stopped in its linked environment");
            }
            return Ok(json!({ "taskId": task.id, "status": status }));
        }
        // Without a link or an answer the task still ends here. Its follower
        // goes on trying to stop it there, over restarts too.
        let stopped = self.stop_task(&there, remote, &key, reason).await;
        let cancelled = match reason {
            None => "Cancelled.".to_owned(),
            Some(reason) => format!("Cancelled: {reason}"),
        };
        let done = match stopped {
            Ok(()) => {
                let ended = ended("cancelled", &cancelled, Some("stopped"));
                self.complete(ended).await
            }
            Err(refused) => {
                let result = format!(
                    "{cancelled} It could not be stopped in {} and may still run there: {}",
                    remote.label, refused.message
                );
                self.complete(ended("cancelled", &result, None)).await
            }
        };
        done.map_err(|error| {
            tracing::warn!(task = %task.id, %error, "a cancel was not recorded");
            failure("orchestration_error", "Unable to record the cancellation.")
        })?;
        Ok(json!({ "taskId": task.id, "status": "cancel_requested" }))
    }

    async fn run_status(&self, caller: &AgentCaller, task: &Subagent) -> Option<String> {
        let remote = present(&task.remote_child)?;
        let run = present(&remote.run_id)?;
        let read = self.recent_runs(&Parent(&caller.thread_id), remote).await;
        run_status(&read.ok()?, run).map(str::to_owned)
    }
}
