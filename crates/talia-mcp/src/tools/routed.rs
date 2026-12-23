//! Tools that take an `environmentId` (`routed` of `McpToolAccess.ts`): the
//! caller is checked here, and the same call then goes to the linked
//! environment, which checks the rest. A call that stays here is checked the
//! same way first. The tool itself never sees
//! `environmentId`.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Registry, Want};
use talia_kernel::{AgentToolFailure, LinkedCall, RemoteTasks};
use talia_model::{RunId, ThreadId};
use talia_provider::McpCapability;

use super::access::{Calling, Services, id_argument, unavailable};
use super::output;
use super::threads::{Launched, SpawnGroups, started_modes, wait_timeout};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput, add_open_tool};

/// What is checked of the caller before its call runs, here or there.
#[derive(Clone, Copy)]
pub(super) enum Check {
    Reads,
    Writes,
    /// It writes if the arguments say so.
    WritesIf(fn(&Map<String, Value>) -> bool),
    /// Starts threads: the modes it asks for are not above its own.
    Launches,
    /// Changes settings: full access here.
    Environment,
    /// `writesEnvironment`: changes what the environment already has, which
    /// work from a link never does here.
    Settings,
}

pub(super) struct Routed<T> {
    services: Arc<Services>,
    name: &'static str,
    check: Check,
    tasks: Want<dyn RemoteTasks>,
    /// How this tool words a refusal.
    refusal: fn(ToolError) -> ToolError,
    /// For a tool that starts a thread, which joins its parent's group.
    groups: Option<Arc<SpawnGroups>>,
    tool: T,
}

/// Adds a tool that also runs in linked environments.
pub(super) fn add_routed(
    app: &mut Registry,
    services: &Arc<Services>,
    name: &'static str,
    check: Check,
    tool: impl Tool + 'static,
) {
    add_routed_with(app, services, name, check, |error| error, tool);
}

/// [`add_routed`] for `t3_thread_launch`, whose thread there joins the
/// caller's group.
pub(super) fn add_launch(
    app: &mut Registry,
    services: &Arc<Services>,
    groups: Arc<SpawnGroups>,
    tool: impl Tool + 'static,
) {
    let name = "t3_thread_launch";
    let tool = Routed {
        services: Arc::clone(services),
        name,
        check: Check::Launches,
        tasks: app.wants(),
        refusal: |error| error,
        groups: Some(groups),
        tool,
    };
    add_open_tool(app, name, tool);
}

pub(super) fn add_routed_with(
    app: &mut Registry,
    services: &Arc<Services>,
    name: &'static str,
    check: Check,
    refusal: fn(ToolError) -> ToolError,
    tool: impl Tool + 'static,
) {
    let tool = Routed {
        services: Arc::clone(services),
        name,
        check,
        tasks: app.wants(),
        refusal,
        groups: None,
        tool,
    };
    add_open_tool(app, name, tool);
}

pub(super) fn refused(failure: AgentToolFailure) -> ToolError {
    ToolError::orchestrator(failure.code, failure.message)
}

/// What a link's work hears it cannot do.
const CHANGES: &str = "change projects or environment settings";

pub(super) const FULL_ACCESS: &str = "Changing projects or environment settings needs a live full-access/default calling thread or a full-access client.";

#[async_trait]
impl<T: Tool> Tool for Routed<T> {
    fn is_available(&self) -> bool {
        self.tool.is_available()
    }

    async fn call(&self, mut call: ToolCall) -> Result<ToolOutput, ToolError> {
        let named = id_argument(&call.arguments, "environmentId").map(str::to_owned);
        call.arguments.shift_remove("environmentId");
        match named {
            Some(named) if named != self.services.environment_id().await? => {
                let answer = self.forward(&call, &named).await;
                answer.map_err(self.refusal)
            }
            _ => {
                // Whatever the tool checks itself comes on top of this.
                self.check(&call, true).await.map_err(self.refusal)?;
                self.tool.call(call).await
            }
        }
    }
}

impl<T: Tool> Routed<T> {
    /// `here`: the call runs on this server, not in a linked environment.
    async fn check(&self, call: &ToolCall, here: bool) -> Result<(), ToolError> {
        let services = &self.services;
        let writes = match self.check {
            Check::Reads => false,
            Check::WritesIf(writes) => writes(&call.arguments),
            Check::Writes | Check::Launches | Check::Environment | Check::Settings => true,
        };
        if !writes {
            return Ok(());
        }
        let calling = services.acting_caller(&call.caller).await?;
        match self.check {
            Check::Launches => started_modes(&calling, &call.arguments).map(|_| ()),
            Check::Environment => calling.full_access(FULL_ACCESS, CHANGES),
            Check::Settings => {
                if here {
                    calling.not_linked(CHANGES)?;
                }
                calling.full_access(FULL_ACCESS, CHANGES)
            }
            _ => Ok(()),
        }
    }

    async fn forward(&self, call: &ToolCall, environment: &str) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        self.check(call, false).await?;
        if self.name == "t3_thread_wait" {
            wait_timeout(&call.arguments)?;
        }
        let answer = services
            .call_there(&call.caller, environment, self.name, call.arguments.clone())
            .await?;
        let answer = self.back(call, environment, answer).await?;
        Ok(output(self.name, &answer))
    }

    /// What is done here once the call was answered there (`afterForwarding`).
    async fn back(
        &self,
        call: &ToolCall,
        environment: &str,
        mut answer: Value,
    ) -> Result<Value, ToolError> {
        let services = &self.services;
        // This server's own setting decides whether agents hear of groups.
        let ungroup = |thread: &mut Value| {
            if let Some(thread) = thread.as_object_mut() {
                thread.shift_remove("group");
            }
        };
        match self.name {
            "t3_thread_list" if !call.caller.thread_groups => {
                let threads = answer.get_mut("threads").and_then(Value::as_array_mut);
                threads.into_iter().flatten().for_each(ungroup);
            }
            "t3_thread_read" if !call.caller.thread_groups => {
                answer.get_mut("thread").into_iter().for_each(ungroup);
            }
            "t3_thread_launch" => {
                let ids = (answer["threadId"].as_str(), answer["runId"].as_str());
                if call.arguments.get("notifyOnCompletion") == Some(&Value::Bool(true))
                    && let (Some(own), (Some(thread), Some(run))) = (call.caller.thread_id(), ids)
                {
                    let launched = Launched {
                        caller: own.clone(),
                        thread: ThreadId::new(thread).map_err(unavailable)?,
                        run: RunId::new(run).map_err(unavailable)?,
                        link: answer["link"].as_str().unwrap_or(thread).to_owned(),
                    };
                    let caller = Arc::clone(&call.caller);
                    let environment = environment.to_owned();
                    services.notify_when_ended_there(caller, environment, launched);
                }
                // A task or a workflow step there belongs to its run here,
                // not to a group.
                let of_a_run = ["delegatedFrom", "workflowRun"]
                    .iter()
                    .any(|key| call.arguments.contains_key(*key));
                if let (Some(groups), Some(own), Some(thread)) = (
                    &self.groups,
                    call.caller.thread_id(),
                    answer["threadId"].as_str(),
                ) && !of_a_run
                {
                    let (caller, thread) = (&call.caller, thread.to_owned());
                    groups.join_there(caller, own, environment, &thread).await;
                }
            }
            // The parent of the thread there is here, so only this side can
            // make a follow-up a task.
            "t3_thread_send" => {
                if let (Some(tasks), Some(own)) = (self.tasks.get(), call.caller.thread_id()) {
                    let sent = tasks.follow_up(own, environment, &call.arguments, answer);
                    return sent.await.map_err(refused);
                }
            }
            _ => {}
        }
        Ok(answer)
    }
}

impl Services {
    /// Runs a tool in a linked environment as this caller
    /// (`PeerForwarding.forward`).
    pub(super) async fn call_there(
        &self,
        caller: &Arc<Caller>,
        environment: &str,
        tool: &str,
        arguments: Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let calling = self.using_links(caller).await?;
        let Some(linked) = self.linked.get() else {
            return Err(ToolError::orchestrator(
                "orchestration_error",
                format!(
                    "This environment is not linked to {environment}. t3_environment_links lists the linked ones."
                ),
            ));
        };
        let sender = match caller.thread_id() {
            Some(id) => Some(json!({
                "environmentId": self.environment_id().await?,
                "threadId": id,
                "title": calling.own("title").unwrap_or_default(),
            })),
            None => None,
        };
        let answer = linked.call(LinkedCall {
            environment_id: environment.to_owned(),
            tool: tool.to_owned(),
            arguments,
            runtime_mode: calling.runtime_mode,
            interaction_mode: calling.interaction_mode,
            sender,
            request_namespace: caller.namespace().to_owned(),
            follower: None,
        });
        answer.await.map_err(refused)
    }

    /// `forwardingCaller`: work a link started never uses this environment's
    /// links. The other side would see this environment instead of that link,
    /// and the fence could not hold.
    pub(super) async fn using_links(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        let calling = self.caller(caller).await?;
        calling.not_linked("use this environment's links")?;
        Ok(calling)
    }
}

/// `t3_environment_links`, `_link` and `_unlink`.
#[derive(Clone, Copy)]
enum Link {
    List,
    Ask,
    Forget,
}

struct LinkTool {
    services: Arc<Services>,
    link: Link,
}

const NOT_LISTED: &str =
    "Not listed: not linked yet. Call t3_environment_link with a hint from the user's words.";

#[async_trait]
impl Tool for LinkTool {
    fn is_available(&self) -> bool {
        self.services.linked.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        let linked = services.linked.get();
        let linked = linked.ok_or_else(|| unavailable("no links"))?;
        if matches!(self.link, Link::List) {
            services.using_links(&call.caller).await?;
            let links = linked.list().await.map_err(refused)?;
            let result = json!({
                "environmentId": services.environment_id().await?,
                "links": links,
                "notListed": NOT_LISTED,
            });
            return Ok(output("t3_environment_links", &result));
        }
        // A link lets every agent here reach the other environment, so it is a
        // setting of this one: full access, and never for work a link started.
        if !call.caller.may(McpCapability::Orchestration) {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This credential cannot control threads.",
            ));
        }
        let calling = services.acting_caller(&call.caller).await?;
        calling.not_linked(CHANGES)?;
        calling.full_access(FULL_ACCESS, CHANGES)?;
        match self.link {
            Link::Forget => {
                let named = id_argument(&call.arguments, "environmentId").unwrap_or_default();
                let mut result = json!({ "environmentId": named });
                let forgotten = linked.unlink(named).await.map_err(refused)?;
                if let (Some(result), Value::Object(forgotten)) =
                    (result.as_object_mut(), forgotten)
                {
                    result.extend(forgotten);
                }
                Ok(output("t3_environment_unlink", &result))
            }
            _ => {
                let caller = services
                    .agent_caller(&call.caller, "t3_environment_link")
                    .await?;
                let asked = linked.ask_for_link(&caller, call.arguments).await;
                Ok(output("t3_environment_link", &asked.map_err(refused)?))
            }
        }
    }
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    for (name, link) in [
        ("t3_environment_links", Link::List),
        ("t3_environment_link", Link::Ask),
        ("t3_environment_unlink", Link::Forget),
    ] {
        let services = Arc::clone(services);
        add_open_tool(app, name, LinkTool { services, link });
    }
}
