//! `create_threads` (`createThreads`, `mcp/OrchestratorMcpService.ts`):
//! several new threads in the caller's project and checkout.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::Want;
use talia_kernel::{
    CreatedThread, DelegatedTasks, DispatchError, DispatchOptions, Dispatched, RecordFilter,
};
use talia_model::{
    ClientCommand, CommandId, EventBody, ProviderInteractionMode, RecordField, Run, RuntimeMode,
    Thread, ThreadId,
};
use talia_prims::{ids, js};
use talia_provider::McpCapability;

use super::grouping::SpawnGroups;
use super::launch::first_line;
use super::links::thread_link;
use super::{Services, output};
use crate::caller::Caller;
use crate::registry::Grant;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::{failed, id_argument, unavailable};

/// The longest title made from a request.
const TITLE_MAX: usize = 80;

pub(super) struct CreateThreads {
    pub services: Arc<Services>,
    /// What a new thread runs with.
    pub delegated: Want<dyn DelegatedTasks>,
    pub groups: Arc<SpawnGroups>,
}

#[async_trait]
impl Tool for CreateThreads {
    fn is_available(&self) -> bool {
        let services = &self.services;
        services.reads.get().is_some()
            && services.dispatcher.get().is_some()
            && self.delegated.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.create(&call.caller, &call.arguments).await
    }
}

/// What every thread of one call shares.
struct Request<'a> {
    caller: &'a Caller,
    agent: &'a Grant,
    parent: Thread,
    run: Run,
    key: String,
}

impl Request<'_> {
    /// An id a retry of the call gets again (`stableCommandId`).
    fn id(&self, kind: &str, operation: Option<&str>, index: usize) -> String {
        let index = index.to_string();
        let namespace = self.agent.credential_id.as_str();
        let mut parts = vec![namespace];
        parts.extend(operation);
        parts.extend([self.key.as_str(), &index]);
        ids::join(&format!("{kind}:mcp"), &parts)
    }

    fn command_id(&self, operation: &str, index: usize) -> Result<CommandId, ToolError> {
        CommandId::new(self.id("command", Some(operation), index)).map_err(unavailable)
    }
}

fn refused(code: &str, message: impl Into<String>) -> ToolError {
    ToolError::orchestrator(code, message.into())
}

/// The sentence an agent reads of a refused command
/// (`userFacingDispatchErrorMessage`).
fn told(error: &DispatchError) -> String {
    let mut messages = vec![error.to_string()];
    let mut cause = std::error::Error::source(error);
    while let Some(error) = cause {
        messages.push(error.to_string());
        cause = error.source();
    }
    let sentence = talia_rules::dispatch_error_message(messages.iter().map(String::as_str));
    sentence.unwrap_or(&messages[0]).to_owned()
}

/// `threadTitle`: the title asked for, the first line of the prompt, or a
/// placeholder that the first message replaces.
fn title(parent: &str, prompt: Option<&str>, asked: Option<&str>, index: usize) -> String {
    let detail = asked.and_then(first_line).or_else(|| {
        let first = js::trim(prompt?).split(['\r', '\n', '\u{2028}', '\u{2029}']);
        { first }.next().map(js::trim)
    });
    let Some(detail) = detail.filter(|detail| !detail.is_empty()) else {
        return format!("{parent} thread {}", index + 1);
    };
    if js::utf16_len(detail) <= TITLE_MAX {
        return detail.to_owned();
    }
    let kept = talia_timeline::grapheme_prefix(detail, TITLE_MAX - 3);
    format!("{kept}...")
}

/// A mode of the request; `inherit` is the parent's.
fn mode<T: serde::de::DeserializeOwned>(
    request: &Value,
    key: &str,
) -> Result<Option<T>, ToolError> {
    match request.get(key).filter(|mode| *mode != "inherit") {
        Some(mode) => serde_json::from_value(mode.clone()).map_err(unavailable),
        None => Ok(None),
    }
}

impl CreateThreads {
    async fn create(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        let agent = caller.agent()?;
        services.acting_caller(caller).await?;
        if !caller.may(McpCapability::Orchestration) {
            return Err(refused(
                "capability_denied",
                "This MCP credential does not grant orchestration capabilities.",
            ));
        }
        let parent = ThreadId::new(agent.thread_id.as_str()).map_err(unavailable)?;
        let fields = [RecordField::Runs];
        let records = services
            .reads()?
            .thread_records(&parent, &fields, RecordFilter::default());
        let records = records.await.map_err(unavailable)?;
        let active = records.runs.into_iter();
        let run = active
            .filter(talia_rules::is_active_run)
            .max_by_key(|run| run.ordinal)
            .filter(|run| {
                run.root_node_id.is_some() && run.provider_instance_id == agent.instance_id
            });
        let Some(run) = run else {
            return Err(refused(
                "parent_not_active",
                "Thread creation requires an active run owned by this MCP provider session.",
            ));
        };
        let key = match id_argument(arguments, "clientRequestId") {
            Some(key) => key.to_owned(),
            None => services.new_id(),
        };
        let request = Request {
            caller,
            agent,
            parent: records.thread,
            run,
            key,
        };
        let threads = arguments.get("threads").and_then(Value::as_array);
        let mut created = Vec::new();
        for (index, thread) in threads.into_iter().flatten().enumerate() {
            created.push(self.one(&request, thread, index).await?);
        }
        Ok(output("create_threads", &json!({ "threads": created })))
    }

    async fn dispatch(
        &self,
        command: Value,
        options: DispatchOptions,
    ) -> Result<Result<Dispatched, DispatchError>, ToolError> {
        let command: ClientCommand = serde_json::from_value(command).map_err(unavailable)?;
        let dispatcher = self.services.dispatcher.get();
        let dispatcher = dispatcher.ok_or_else(|| unavailable("no dispatcher"))?;
        Ok(dispatcher.dispatch(command.into(), options).await)
    }

    async fn one(
        &self,
        request: &Request<'_>,
        asked: &Value,
        index: usize,
    ) -> Result<Value, ToolError> {
        let services = &self.services;
        let parent = &request.parent;
        let number = index + 1;
        let command_id = request.command_id("create-thread", index)?;
        let thread_id = ThreadId::new(request.id("thread", None, index)).map_err(unavailable)?;
        let text = |key: &str| asked.get(key).and_then(Value::as_str).map(js::trim);
        let delegated = self.delegated.get();
        let delegated = delegated.ok_or_else(|| unavailable("no provider checks"))?;
        let resolved = delegated
            .created_thread(CreatedThread {
                parent,
                command_id: &command_id,
                thread_id: &thread_id,
                target: asked.get("target").cloned(),
                runtime_mode: mode::<RuntimeMode>(asked, "runtimeMode")?,
                interaction_mode: mode::<ProviderInteractionMode>(asked, "interactionMode")?,
            })
            .await
            .map_err(|failure| refused(failure.code, failure.message))?;

        let prompt = text("prompt");
        let mut command = json!({
            "type": "thread.create",
            "createdBy": "agent",
            "creationSource": "mcp",
            "commandId": command_id,
            "threadId": thread_id,
            "projectId": parent.project_id,
            "title": title(parent.title.as_str(), prompt, text("title"), index),
            "modelSelection": resolved.selection,
            "runtimeMode": resolved.runtime_mode,
            "interactionMode": resolved.interaction_mode,
            "branch": parent.branch,
            "worktreePath": parent.worktree_path,
        });
        if text("title").is_some_and(|title| !title.is_empty()) {
            command["titleRenamed"] = json!(true);
        }
        if let Some(Some(overrides)) = &parent.tool_overrides {
            command["toolOverrides"] = json!(overrides);
        }
        if let Some(Some(origin)) = &parent.link_origin {
            command["linkOrigin"] = json!(origin);
        }
        let message = prompt.map(|prompt| {
            json!({
                "senderThreadId": request.agent.thread_id,
                "messageId": request.id("message", None, index),
                "text": prompt,
                "attachments": [],
            })
        });
        if let Some(message) = &message {
            command["initialMessage"] = message.clone();
        }
        let created = self.dispatch(command, DispatchOptions::default()).await?;
        let created = created.map_err(|error| {
            refused(
                "orchestration_error",
                format!("Unable to create thread {number}: {}", told(&error)),
            )
        })?;

        // A receipt can appear after the target is resolved: the thread's own
        // selection is what counts.
        let fields = [RecordField::Runs];
        let load = async || {
            let records =
                services
                    .reads()?
                    .thread_records(&thread_id, &fields, RecordFilter::default());
            records.await.map_err(failed)
        };
        let records = load().await?;
        let selection = records.thread.model_selection;
        // A replayed creation that carried no prompt has no run yet. Of an old one
        // the log keeps the receipt but not the run's event; the run is there.
        let sent = request.id("message", None, index);
        let started = created
            .events
            .iter()
            .any(|stored| matches!(stored.event.body, EventBody::RunCreated(_)))
            || { records.runs.iter() }.any(|run| run.user_message_id.as_str() == sent);
        if let Some(mut message) = message.filter(|_| !started) {
            let current = ThreadId::new(request.agent.thread_id.as_str());
            let current = current.map_err(unavailable)?;
            let current = services.reads()?.find_thread(&current).await;
            let current = current.map_err(failed)?;
            let current = current.ok_or_else(|| unavailable("the calling thread is gone"))?;
            message["type"] = json!("message.dispatch");
            message["createdBy"] = json!("agent");
            message["creationSource"] = json!("mcp");
            message["commandId"] = json!(request.command_id("dispatch-thread", index)?);
            message["threadId"] = json!(thread_id);
            message["modelSelection"] = json!(selection);
            message["dispatchMode"] = json!({ "type": "start_immediately" });
            let options = DispatchOptions {
                mode_limit: Some((current.runtime_mode, current.interaction_mode)),
                ..DispatchOptions::default()
            };
            self.dispatch(message, options)
                .await?
                .map_err(|error| match &error {
                    DispatchError::AboveModeLimit {
                        thread_id,
                        mode,
                        runtime_mode,
                        interaction_mode,
                        ..
                    } => refused(
                        &format!("{mode}_mode_escalation_denied"),
                        format!(
                            "Thread {thread_id} now runs in {}/{} mode, above this thread's.",
                            runtime_mode.as_str(),
                            interaction_mode.as_str()
                        ),
                    ),
                    DispatchError::ProviderDisabled { .. } => {
                        refused("invalid_request", error.to_string())
                    }
                    _ => refused(
                        "orchestration_error",
                        format!("Unable to start thread {number}: {}", told(&error)),
                    ),
                })?;
        }

        let records = load().await?;
        let run = records.runs.iter().max_by_key(|run| run.ordinal);
        let record = json!({
            "type": "thread.created.record",
            "commandId": request.command_id("record-created-thread", index)?,
            "parentThreadId": request.agent.thread_id,
            "parentRunId": request.run.id,
            "parentNodeId": request.run.root_node_id,
            "targetThreadId": thread_id,
            "targetRunId": run.map(|run| &run.id),
        });
        let recorded = self.dispatch(record, DispatchOptions::default()).await?;
        recorded.map_err(|error| {
            refused(
                "orchestration_error",
                format!(
                    "Unable to record thread {number} in the parent timeline: {}",
                    told(&error)
                ),
            )
        })?;
        // A retry leaves the thread's group to the user. One that raced the
        // first call only shows as a replay.
        if !resolved.is_retry && !created.replayed {
            let parent = ThreadId::new(request.agent.thread_id.as_str());
            let parent = parent.map_err(unavailable)?;
            self.groups
                .join(request.caller, &parent, thread_id.clone())
                .await;
        }

        let thread = &records.thread;
        let environment = services.environment_id().await?;
        let title = thread.title.as_str();
        Ok(json!({
            "threadId": thread_id,
            "link": thread_link(environment, thread_id.as_str(), title),
            "runId": run.map(|run| &run.id),
            "status": run.map_or("idle", |run| run.status.as_str()),
            "title": title,
            "createdBy": thread.created_by,
            "creationSource": thread.creation_source,
            "providerInstanceId": selection.instance_id,
            "model": selection.model,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_thread_is_named_as_upstream_names_it() {
        let named = |prompt: Option<&str>, asked: Option<&str>| title("Parent", prompt, asked, 1);
        assert_eq!(named(Some("Do it.\nAll of it."), None), "Do it.");
        assert_eq!(named(Some("Do it."), Some("\n  Named  \nmore")), "Named");
        assert_eq!(named(None, None), "Parent thread 2");
        let long = "a".repeat(81);
        assert_eq!(named(None, Some(&long)), format!("{}...", "a".repeat(77)));
        assert_eq!(named(None, Some(&"a".repeat(80))), "a".repeat(80));
    }
}
