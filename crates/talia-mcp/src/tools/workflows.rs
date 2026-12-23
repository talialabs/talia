//! `t3_workflow` (`toolkits/workflow`): the durable workflow runs. Only clients
//! from outside a thread are listed it; an agent in a thread uses the CLI.
//!
//! Starting and changing runs takes a caller with the most access there is: a
//! workflow picks its own modes, and a hook's path holds its secret. A signal or
//! a withdrawn question goes on with a waiting run, so it takes the same.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::Want;
use talia_kernel::{SignalDelivery, WorkflowFilter, WorkflowRefusal, WorkflowRuns};
use talia_provider::McpCapability;

use super::access::{Services, id_argument, unavailable};
use super::output;
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use talia_prims::js;

const WHAT: &str = "start or change workflow runs, or read hook paths";
const PAGE: u32 = 500;
/// The texts upstream refuses when blank, in the order of its schema. The
/// advertised schema says so of none of them.
const NOT_BLANK: [&str; 11] = [
    "workflow",
    "idempotencyKey",
    "runId",
    "tag",
    "subject",
    "kind",
    "wait",
    "key",
    "channel",
    "signalId",
    "before",
];

pub(super) struct Workflows {
    pub services: Arc<Services>,
    pub runs: Want<dyn WorkflowRuns>,
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::orchestrator("invalid_request", message)
}

fn refused(refusal: WorkflowRefusal) -> ToolError {
    match refusal {
        WorkflowRefusal::Refused(message) => invalid(message),
        WorkflowRefusal::Failed(error) => unavailable(error),
    }
}

fn needs<T>(value: Option<T>, name: &str) -> Result<T, ToolError> {
    value.ok_or_else(|| invalid(format!("This action needs `{name}`.")))
}

/// An exact name, which keeps its spaces.
fn exact<'a>(arguments: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    arguments.get(key).and_then(Value::as_str)
}

#[async_trait]
impl Tool for Workflows {
    fn is_available(&self) -> bool {
        self.runs.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let arguments = &call.arguments;
        let blank = NOT_BLANK
            .into_iter()
            .find(|key| exact(arguments, key).is_some_and(|text| js::trim(text).is_empty()));
        if let Some(key) = blank {
            return Err(ToolError::InvalidArguments(format!(
                "Expected a non-blank string\n  at [\"{key}\"]"
            )));
        }
        let action = exact(arguments, "action").unwrap_or_default();
        if !matches!(action, "list" | "read" | "questions" | "store") {
            self.may_change(&call).await?;
        }
        let result = self.run(&call.caller, action, arguments).await?;
        Ok(output("t3_workflow", &result))
    }
}

impl Workflows {
    async fn may_change(&self, call: &ToolCall) -> Result<(), ToolError> {
        if !call.caller.may(McpCapability::Orchestration) {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This credential cannot control threads.",
            ));
        }
        let calling = self.services.acting_caller(&call.caller).await?;
        calling.not_linked(WHAT)?;
        calling.broadest_access(WHAT)
    }

    async fn run(
        &self,
        caller: &Caller,
        action: &str,
        arguments: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let runs = self.runs.get();
        let runs = runs.ok_or_else(|| unavailable("no workflows"))?;
        let run_id = || needs(id_argument(arguments, "runId"), "runId");
        match action {
            "questions" => {
                let mut questions = runs.questions().await.map_err(refused)?;
                if let Some(kind) = exact(arguments, "kind") {
                    questions.retain(|question| question["kind"] == kind);
                }
                Ok(json!({ "questions": questions }))
            }
            "store" => {
                let prefix = exact(arguments, "key").unwrap_or_default();
                let entries = runs.stored(prefix).await.map_err(refused)?;
                Ok(json!({ "entries": entries }))
            }
            "list" => {
                let asked = arguments.get("limit").and_then(Value::as_u64);
                let asked = asked.and_then(|limit| u32::try_from(limit).ok());
                let before = id_argument(arguments, "before");
                let paged = asked.is_some() || before.is_some();
                let limit = asked.unwrap_or(PAGE);
                let owned = |key: &str| exact(arguments, key).map(str::to_owned);
                let filter = WorkflowFilter {
                    status: owned("status"),
                    tag: owned("tag"),
                    subject: owned("subject"),
                    before: before.map(str::to_owned),
                    // One more than asked, to tell whether more follow.
                    limit: paged.then(|| limit.saturating_add(1)),
                };
                let mut listed = runs.runs(filter).await.map_err(refused)?;
                if !paged {
                    return Ok(json!({ "runs": listed }));
                }
                let limit = limit as usize;
                let more = listed.len() > limit;
                listed.truncate(limit);
                Ok(json!({ "runs": listed, "more": more }))
            }
            "read" => runs.run(run_id()?).await.map_err(refused),
            "hooks" => {
                let hooks = runs.hooks().await.map_err(refused)?;
                Ok(json!({ "hooks": hooks }))
            }
            "start" => {
                let name = needs(id_argument(arguments, "workflow"), "workflow")?;
                let key = id_argument(arguments, "idempotencyKey");
                let key = needs(key, "idempotencyKey")?;
                let input = arguments.get("input").cloned();
                let input = input.unwrap_or_else(|| json!({}));
                let id = runs.start(name, input, key).await.map_err(refused)?;
                runs.run(&id).await.map_err(refused)
            }
            "signal" => {
                let value = needs(arguments.get("value"), "value")?.clone();
                let run = (id_argument(arguments, "runId"), exact(arguments, "wait"));
                let channel = (
                    id_argument(arguments, "workflow"),
                    exact(arguments, "channel"),
                );
                let by_run = run.0.is_some() || run.1.is_some();
                if by_run && (channel.0.is_some() || channel.1.is_some()) {
                    return Err(invalid(
                        "Address a signal with `runId` and `wait`, or with `workflow` and `channel`, not both.",
                    ));
                }
                let address = match (run, channel) {
                    ((Some(run_id), Some(wait)), _) => json!({ "runId": run_id, "wait": wait }),
                    (_, (Some(workflow), Some(channel))) => {
                        json!({ "workflow": workflow, "channel": channel })
                    }
                    _ => {
                        return Err(invalid(
                            "Address a signal with `runId` and `wait`, or `workflow` and `channel`.",
                        ));
                    }
                };
                let id = id_argument(arguments, "signalId")
                    .map_or_else(|| self.services.new_id(), str::to_owned);
                // The client's own name: an answer says who gave it, and no one
                // can claim another's.
                let answered_by = caller.outside().map(|client| client.label.clone());
                let delivery = runs.signal(address, value, &id, answered_by).await;
                Ok(match delivery.map_err(refused)? {
                    SignalDelivery::Delivered => json!({ "delivery": "delivered" }),
                    SignalDelivery::Buffered => json!({ "delivery": "buffered" }),
                    // Older CLIs read only `delivered` and `buffered`.
                    SignalDelivery::AlreadyDelivered => {
                        json!({ "delivery": "delivered", "alreadyDelivered": true })
                    }
                })
            }
            "withdraw" => {
                let id = run_id()?;
                let wait = needs(exact(arguments, "wait"), "wait")?;
                let by = match (caller.thread_id(), caller.outside()) {
                    (Some(thread), _) => format!("thread {}", thread.as_str()),
                    (None, Some(client)) => client.label.clone(),
                    (None, None) => "a person".to_owned(),
                };
                let reason = exact(arguments, "reason").map(str::to_owned);
                let taken = runs.withdraw(id, wait, &by, reason).await;
                let withdrawal = match taken.map_err(refused)? {
                    true => "withdrawn",
                    false => "not_open",
                };
                let mut shown = Map::from_iter([("withdrawal".to_owned(), withdrawal.into())]);
                if let Value::Object(run) = runs.run(id).await.map_err(refused)? {
                    shown.extend(run);
                }
                Ok(Value::Object(shown))
            }
            "store_set" | "store_delete" => {
                let key = needs(exact(arguments, "key"), "key")?;
                let value = match action {
                    "store_set" => Some(needs(arguments.get("value"), "value")?.clone()),
                    _ => None,
                };
                runs.store(key, value).await.map_err(refused)?;
                let entries = runs.stored(key).await.map_err(refused)?;
                Ok(json!({ "entries": entries }))
            }
            "resume" => {
                let id = run_id()?;
                runs.resume(id).await.map_err(refused)?;
                runs.run(id).await.map_err(refused)
            }
            // The arguments' schema names no other action.
            _ => {
                let id = run_id()?;
                let reason = exact(arguments, "reason").map(str::to_owned);
                runs.cancel(id, reason).await.map_err(refused)?;
                runs.run(id).await.map_err(refused)
            }
        }
    }
}
