//! The records of a running turn, and what the server's events make of them
//! (`emitText`, `emitTool`, `showRequest`, `finishTurn` and `onTurnEvent` of
//! `v2/adapter.ts`).

mod missed;
mod recovered;

use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value, json};
use talia_agent_names::stored_label;
use talia_claude_events::shared::{Report, notification};
use talia_contracts::{
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::failure::{FailureInput, FailurePlace, provider_failure, retry_item};
use talia_provider::{AdapterEvent, Disposition, McpSessions, TerminalStatus, TurnFailure};

use super::place::{Place, Running, Shown};
use super::steer::Steer;

use crate::permissions::request_kind;
use crate::session::{Out, events, record};
use crate::tool_items::File;

/// A text or reasoning block that has not ended.
struct Block {
    kind: &'static str,
    started: Timestamp,
    text: String,
}

#[derive(Default)]
struct Usage {
    input: i64,
    cached: i64,
    cache_write: i64,
    output: i64,
    reasoning: i64,
}

struct Retry {
    retry: ProviderRetry,
    failure: ProviderFailure,
    started: Timestamp,
}

/// How a turn ended.
#[derive(Clone)]
pub(crate) enum End {
    Completed,
    Interrupted,
    Failed(Box<ProviderFailure>),
}

impl End {
    pub fn status(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::Failed(_) => "failed",
        }
    }

    pub fn failed(message: &str, class: FailureClass) -> Self {
        Self::Failed(Box::new(provider_failure(FailureInput {
            message: Some(message),
            class: Some(class),
            ..FailureInput::default()
        })))
    }
}

/// Where the history of a turn begins (`before`).
#[derive(Clone)]
pub(crate) enum Since {
    /// With the first message there is.
    Start,
    After(String),
    With(String),
}

pub(crate) struct Turn {
    pub place: Arc<Place>,
    /// The thread the run planned, which its end names.
    pub planned_thread: ProviderThreadId,
    /// The provider turn as it was started.
    pub record: Map<String, Value>,
    /// The tokens the model takes, when the folder's list says.
    pub window: Option<i64>,
    texts: IndexMap<String, Block>,
    tools: IndexMap<String, Running>,
    usage: Usage,
    last_step: Option<Value>,
    steps: u32,
    started_steps: u32,
    models: IndexSet<String>,
    retry: Option<Retry>,
    plan: Option<PlanId>,
    /// The compaction that runs: its item and when it began.
    compaction: Option<(String, Timestamp)>,
    compactions: u32,
    /// The turn began while an earlier execution's end was still to come:
    /// nothing counts before its own execution starts.
    pub awaiting_start: bool,
    /// What this server's own tools answered.
    mcp: Arc<McpSessions>,
    /// The thread they were called for: a subagent has those of the one at the
    /// top.
    pub tools_thread: ThreadId,
    /// The sent messages a script's calls were looked up for, and its pages.
    taken_messages: HashMap<String, Option<String>>,
    taken_pages: HashSet<String>,
    pub used_subagents: bool,
    /// The last text it ended.
    pub answer: Option<String>,
    /// The same, with its id and start, as long as no tool was called since.
    closing: Option<(String, Timestamp, String)>,
    /// Stop was asked for.
    pub interrupted: bool,
    /// The prompt is not sent yet.
    pub unsent: bool,
    /// What was sent into the turn and the model has not read, by the inbox id.
    pub steers: IndexMap<String, Steer>,
    /// The inbox ids that were delivered or dropped.
    pub settled_inbox: HashSet<String>,
    /// How an execution ended that the turn outlasts.
    pub held_end: Option<End>,
    /// Where its history begins, when that is not its prompt.
    pub began: Option<Since>,
    /// The events were lost for a while, and what it used with them.
    pub missed_events: bool,
}

impl Deref for Turn {
    type Target = Place;

    fn deref(&self) -> &Place {
        &self.place
    }
}

impl Turn {
    pub fn new(
        place: Place,
        planned_thread: ProviderThreadId,
        record: Map<String, Value>,
        window: Option<i64>,
        mcp: Arc<McpSessions>,
    ) -> Self {
        Self {
            tools_thread: place.thread.clone(),
            place: Arc::new(place),
            planned_thread,
            record,
            window,
            texts: IndexMap::new(),
            tools: IndexMap::new(),
            usage: Usage::default(),
            last_step: None,
            steps: 0,
            started_steps: 0,
            models: IndexSet::new(),
            retry: None,
            plan: None,
            compaction: None,
            compactions: 0,
            awaiting_start: false,
            mcp,
            taken_messages: HashMap::new(),
            taken_pages: HashSet::new(),
            used_subagents: false,
            answer: None,
            closing: None,
            interrupted: false,
            unsent: false,
            steers: IndexMap::new(),
            settled_inbox: HashSet::new(),
            held_end: None,
            began: None,
            missed_events: false,
        }
    }

    /// `emitText` of a block: what the event adds, replaces or ends.
    fn text(&mut self, out: &mut Out, kind: &'static str, data: &Value, ended: bool) {
        let message = data["assistantMessageID"].as_str().unwrap_or_default();
        let ordinal = data["ordinal"].as_i64().unwrap_or(0);
        self.block(out, kind, message, ordinal, ended, |shown| {
            if let Some(delta) = data["delta"].as_str() {
                shown.push_str(delta);
            } else if let Some(text) = data["text"].as_str() {
                text.clone_into(shown);
            }
        });
    }

    /// `change` is made to what the block says.
    fn block(
        &mut self,
        out: &mut Out,
        kind: &'static str,
        message: &str,
        ordinal: i64,
        ended: bool,
        change: impl FnOnce(&mut String),
    ) {
        let native = format!("{message}:{kind}:{ordinal}");
        let block = self.texts.entry(native.clone()).or_insert_with(|| Block {
            kind,
            started: out.now,
            text: String::new(),
        });
        change(&mut block.text);
        let (started, text) = (block.started, block.text.clone());
        if ended {
            self.texts.shift_remove(&native);
        }
        self.emit_text(out, &native, kind, started, &text, ended, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_text(
        &mut self,
        out: &mut Out,
        native: &str,
        kind: &str,
        started: Timestamp,
        text: &str,
        ended: bool,
        phase: Option<&str>,
    ) {
        if text.is_empty() {
            return;
        }
        let status = if ended { "completed" } else { "running" };
        let completed = ended.then_some(out.now);
        if ended && kind == "text" {
            self.answer = Some(text.to_owned());
            self.closing = Some((native.to_owned(), started, text.to_owned()));
        }
        let node_kind = if kind == "text" {
            "assistant_message"
        } else {
            "reasoning"
        };
        self.node(out, native, node_kind, status, started, completed);
        let mut item = self.base(out, native, status, started, completed);
        if kind == "text" {
            let driver = out.driver().clone();
            let id = derive::message_from_provider_item(&driver, native);
            out.message(json!({
                "createdBy": "agent",
                "creationSource": "provider",
                "id": id,
                "threadId": self.thread,
                "runId": self.run,
                "nodeId": item["nodeId"],
                "role": "assistant",
                "text": text,
                "attachments": [],
                "streaming": !ended,
                "createdAt": started,
                "updatedAt": out.now,
            }));
            item.insert("type".to_owned(), json!("assistant_message"));
            item.insert("messageId".to_owned(), json!(id));
        } else {
            item.insert("type".to_owned(), json!("reasoning"));
        }
        item.insert("text".to_owned(), json!(text));
        item.insert("streaming".to_owned(), json!(!ended));
        if let Some(phase) = phase {
            item.insert("phase".to_owned(), json!(phase));
        }
        out.item(Value::Object(item));
    }

    /// A report reached the turn that runs, and no wake (`emitDeliveredReport`).
    pub fn notified(&mut self, out: &mut Out, inbox: &str, report: &Report) {
        // It can come right after the answer, which the reply to it must not
        // fold away.
        if let Some((native, started, text)) = self.closing.take() {
            let phase = Some("final_answer");
            self.emit_text(out, &native, "text", started, &text, true, phase);
            self.closing = None;
        }
        let shown = notification(std::slice::from_ref(report));
        let Some(Ok(Value::Object(shown))) = shown.map(serde_json::to_value) else {
            return;
        };
        let now = out.now;
        let mut item = self.base(out, inbox, "completed", now, Some(now));
        item.insert("nodeId".to_owned(), json!(self.root));
        item.insert("type".to_owned(), json!("notification"));
        item.extend(shown);
        out.item(Value::Object(item));
    }

    /// The model read what another client sent (`emitExternalPrompt`).
    pub fn prompted(&mut self, out: &mut Out, inbox: &str, text: &str) {
        // History names the message the same, so it is not shown twice.
        let message = derive::message_from_provider_item(out.driver(), inbox);
        let now = out.now;
        out.message(json!({
            "createdBy": "user",
            "creationSource": "provider",
            "id": message,
            "threadId": self.thread,
            "runId": self.run,
            "nodeId": self.root,
            "role": "user",
            "text": text,
            "attachments": [],
            "streaming": false,
            "createdAt": now,
            "updatedAt": now,
        }));
        let mut item = self.base(out, inbox, "completed", now, Some(now));
        let rest = json!({
            "nodeId": self.root,
            "createdBy": "user",
            "creationSource": "provider",
            "type": "user_message",
            "messageId": message,
            "inputIntent": "turn_start",
            "text": text,
            "attachments": [],
        });
        if let Value::Object(rest) = rest {
            item.extend(rest);
        }
        out.item(Value::Object(item));
    }

    /// The tool of a call.
    pub fn called(&self, id: &str) -> Option<&Running> {
        self.tools.get(id)
    }

    /// Takes a call out of the turn, which it outlasts.
    pub fn release(&mut self, id: &str) -> Option<Running> {
        self.tools.shift_remove(id)
    }

    /// Whether OpenCode can let one of the calls go on beside the turn.
    pub fn can_background(&self) -> bool {
        self.tools.values().any(|it| it.can_background)
    }

    /// The name of the tool a permission request names.
    pub fn tool_name(&self, id: &str) -> Option<&str> {
        self.tools.get(id).map(|tool| tool.name.as_str())
    }

    /// The call `id` is over.
    pub fn end_call(&mut self, out: &mut Out, id: &str, status: &'static str, result: &Value) {
        self.tool(out, id, status, result);
        self.tools.shift_remove(id);
    }

    /// `emitTool`. `result` is the event that ended the call.
    fn tool(&mut self, out: &mut Out, id: &str, status: &'static str, result: &Value) {
        let Some(tool) = self.tools.get(id) else {
            return;
        };
        let (tool, name) = (tool.clone(), tool.name.clone());
        if name == "todowrite" {
            if status == "running" {
                return;
            }
            let todos = result["metadata"]["todos"].as_array();
            if status == "completed"
                && let Some(todos) = todos
            {
                self.todo(out, todos);
                return;
            }
        }
        let metadata = &result["metadata"];
        let native = format!("{}{id}", self.scope);
        // A call that still runs has shown nothing.
        let shown_to_user = if status == "running" {
            recovered::Shown::default()
        } else {
            self.sent_messages(&native, result)
        };
        let content = result["content"].as_array().map_or(&[][..], Vec::as_slice);
        let text = content
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let files: Vec<File<'_>> = content
            .iter()
            .filter(|part| part["type"] == "file")
            .filter_map(|part| {
                Some(File {
                    url: part["uri"].as_str()?,
                    mime: part["mime"].as_str()?,
                })
            })
            .collect();
        let output = if result["error"].is_object() {
            result["error"]["message"].as_str()
        } else {
            (status != "running").then_some(text.as_str())
        };
        let stripped =
            output.and_then(|output| recovered::without_sent(&name, output, &shown_to_user));
        let shown = if matches!(status, "completed" | "failed") && !result["error"].is_object() {
            metadata
        } else {
            &Value::Null
        };
        let shown = Shown {
            output: stripped.as_deref(),
            metadata: shown,
            files: &files,
            task: None,
        };
        let item = self.place.tool(out, id, &tool, status, &shown);
        if status != "running" {
            let started = tool.started.unwrap_or(out.now);
            self.recovered(out, &native, &item, result, shown_to_user, started);
        }
    }

    /// `emitTodo`: the list of steps OpenCode keeps.
    fn todo(&mut self, out: &mut Out, todos: &[Value]) {
        let Some(plan) = self.plan.clone() else {
            return;
        };
        let native = format!("todo:{}", self.id);
        let steps: Vec<Value> = todos
            .iter()
            .enumerate()
            .filter(|(_, todo)| todo["status"] != "cancelled")
            .map(|(index, todo)| {
                let text = js::trim(todo["content"].as_str().unwrap_or_default());
                let status = match todo["status"].as_str() {
                    Some("completed") => "completed",
                    Some("in_progress") => "running",
                    _ => "pending",
                };
                json!({
                    "id": format!("{native}:{}", index + 1),
                    "text": if text.is_empty() { format!("Todo {}", index + 1) } else { text.to_owned() },
                    "status": status,
                })
            })
            .collect();
        let now = out.now;
        self.node(out, &native, "todo_list", "completed", now, Some(now));
        let mut item = self.base(out, &native, "completed", now, Some(now));
        let done = steps.iter().all(|step| step["status"] == "completed");
        out.plan(json!({
            "id": plan,
            "threadId": self.thread,
            "runId": self.run,
            "nodeId": item["nodeId"],
            "kind": "todo_list",
            "status": if done { "completed" } else { "active" },
            "steps": steps,
        }));
        item.insert("type".to_owned(), json!("todo_list"));
        item.insert("title".to_owned(), json!("Todo list"));
        item.insert("planId".to_owned(), json!(plan));
        item.insert("steps".to_owned(), Value::Array(steps));
        out.item(Value::Object(item));
    }

    /// `emitCompaction`
    fn emit_compaction(&mut self, out: &mut Out, status: &str, summary: Option<&str>) {
        let Some((native, started)) = self.compaction.clone() else {
            return;
        };
        let completed = (status != "running").then_some(out.now);
        let mut item = self.base(out, &native, status, started, completed);
        item.insert("nodeId".to_owned(), json!(self.root));
        item.insert("type".to_owned(), json!("compaction"));
        item.insert("driver".to_owned(), json!(out.driver()));
        let title = match status {
            "running" => "Compacting context",
            "completed" => "Context compacted",
            "failed" => "Compaction failed",
            _ => "Compaction interrupted",
        };
        item.insert("title".to_owned(), json!(title));
        if let Some(summary) = summary.filter(|it| !it.is_empty()) {
            item.insert("summary".to_owned(), json!(summary));
        }
        out.item(Value::Object(item));
        // The step before would otherwise stand for what the context holds.
        if status == "completed" {
            self.last_step = None;
        }
        if status != "running" {
            self.compaction = None;
        }
    }

    pub fn set_plan(&mut self, plan: PlanId) {
        self.plan.get_or_insert(plan);
    }

    /// `stepTokenUsage`
    fn step_usage(&self, step: &Value, now: Timestamp) -> Value {
        let count = |value: &Value| value.as_i64().unwrap_or(0);
        let input =
            count(&step["input"]) + count(&step["cache"]["read"]) + count(&step["cache"]["write"]);
        json!({
            "usedTokens": input + count(&step["output"]),
            "maxTokens": self.window,
            "inputTokens": input,
            "cachedInputTokens": count(&step["cache"]["read"]),
            "outputTokens": count(&step["output"]),
            "reasoningOutputTokens": count(&step["reasoning"]),
            "updatedAt": now,
        })
    }

    /// `turnTokenUsage`
    fn turn_usage(&self, status: &str) -> Value {
        let missed = self.missed_events || self.steps > self.started_steps;
        let mut usage = json!({});
        if !self.models.is_empty() && !missed {
            usage["models"] = json!(self.models.iter().collect::<Vec<_>>());
        }
        usage["usageScope"] = "main_agent".into();
        if self.steps == 0 {
            usage["usageStatus"] = "unavailable".into();
        } else {
            let complete =
                status == "completed" && !self.missed_events && self.steps >= self.started_steps;
            usage["usageStatus"] = if complete { "complete" } else { "partial" }.into();
            usage["inputTokens"] = self.usage.input.into();
            usage["cachedInputTokens"] = self.usage.cached.into();
            usage["cacheCreationTokens"] = self.usage.cache_write.into();
            usage["outputTokens"] = self.usage.output.into();
            usage["reasoningTokens"] = self.usage.reasoning.into();
        }
        usage["hasSubagents"] = self.used_subagents.into();
        usage
    }

    /// `emitProviderTurn`
    pub fn send(&self, out: &mut Out, fields: Map<String, Value>) {
        self.send_with(out, fields, None);
    }

    /// `kept`: the requests that outlast the turn.
    fn send_with(
        &self,
        out: &mut Out,
        fields: Map<String, Value>,
        kept: Option<Vec<RuntimeRequestId>>,
    ) {
        match record::<ProviderTurn>(out.driver(), Value::Object(fields)) {
            Ok(turn) => out.push(AdapterEvent::TurnUpdated {
                thread: Some(self.thread.clone()),
                turn: Box::new(turn),
                retained_requests: kept,
            }),
            Err(error) => tracing::error!(%error, "dropped a provider turn of OpenCode"),
        }
    }

    fn failure_key(&self) -> String {
        format!("terminal-failure:{}", self.id)
    }

    /// `emitRetry`
    fn emit_retry(&mut self, out: &mut Out, status: &str, failure: Option<&ProviderFailure>) {
        if self.retry.is_none() {
            return;
        }
        let ordinal = self.ordinal(&self.failure_key());
        let Some(retry) = &self.retry else { return };
        let status = match status {
            "running" => ItemStatus::Running,
            "completed" => ItemStatus::Completed,
            "interrupted" => ItemStatus::Interrupted,
            _ => ItemStatus::Failed,
        };
        let place = FailurePlace {
            id: None,
            driver: out.driver().clone(),
            thread: self.thread.clone(),
            run: self.run.clone(),
            node: Some(self.root.clone()),
            provider_thread: self.provider_thread.clone(),
            provider_turn: self.id.clone(),
            ordinal: u64::try_from(ordinal).unwrap_or(0),
        };
        let item = retry_item(
            place,
            failure.cloned().unwrap_or_else(|| retry.failure.clone()),
            retry.retry.clone(),
            status,
            retry.started,
            out.now,
        );
        out.push(AdapterEvent::TurnItemUpdated {
            item: Box::new(item),
            rate_limited: None,
            retry_model: None,
            session_scoped: false,
        });
    }

    /// `updateRetry`: OpenCode asks the model again in `delay` milliseconds.
    fn retries(&mut self, out: &mut Out, data: &Value, delay: i64) {
        let attempt = data["attempt"].as_i64().unwrap_or(1);
        let retry = ProviderRetry {
            // OpenCode counts the first request as attempt 1.
            attempt: u64::try_from(attempt - 1).unwrap_or(0).max(1),
            max_attempts: None,
            retry_delay_ms: Some(u64::try_from(delay).unwrap_or(0)),
        };
        let started = self.retry.as_ref().map_or(out.now, |it| it.started);
        self.retry = Some(Retry {
            retry,
            failure: failure_of(&data["error"], Some(true)),
            started,
        });
        self.emit_retry(out, "running", None);
    }

    /// The model answers again.
    fn retried(&mut self, out: &mut Out) {
        self.emit_retry(out, "completed", None);
        self.retry = None;
    }

    /// The root node of a subagent's turn, which no run of talia's has.
    pub fn root_turn(&self, asked: &Value, status: &str, completed: Option<Timestamp>) -> Value {
        json!({
            "id": self.root,
            "threadId": self.thread,
            "runId": null,
            "parentNodeId": null,
            "rootNodeId": self.root,
            "kind": "root_turn",
            "status": status,
            "countsForRun": false,
            "providerThreadId": self.provider_thread,
            "providerTurnId": self.id,
            "nativeItemRef": asked,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": self.record.get("startedAt"),
            "completedAt": completed,
        })
    }

    /// What a subagent was told, in its thread
    /// (`makeSubagentConversationArtifacts`).
    pub fn prompt(&mut self, out: &mut Out, native: &str, text: &str, sender: &ThreadId) {
        let driver = out.driver().clone();
        let message = derive::message_from_provider_item(&driver, native);
        let now = out.now;
        out.message(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": message,
            "threadId": self.thread,
            "runId": null,
            "nodeId": self.root,
            "role": "user",
            "senderThreadId": sender,
            "text": text,
            "attachments": [],
            "streaming": false,
            "createdAt": now,
            "updatedAt": now,
        }));
        let ordinal = self.ordinal(native);
        out.item(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": derive::turn_item_from_provider_item(&driver, native),
            "threadId": self.thread,
            "runId": null,
            "nodeId": self.root,
            "providerThreadId": self.provider_thread,
            "providerTurnId": self.id,
            "nativeItemRef": out.native_ref(native, "weak"),
            "parentItemId": null,
            "ordinal": ordinal,
            "status": "completed",
            "title": null,
            "startedAt": now,
            "completedAt": now,
            "updatedAt": now,
            "type": "user_message",
            "messageId": message,
            "senderThreadId": sender,
            "inputIntent": "turn_start",
            "text": text,
            "attachments": [],
        }));
    }

    /// Ends the texts and calls still open.
    pub fn close_blocks(&mut self, out: &mut Out, end: &End) {
        let open: Vec<(String, &'static str, Timestamp, String)> = self
            .texts
            .drain(..)
            .map(|(native, block)| (native, block.kind, block.started, block.text))
            .collect();
        for (native, kind, started, text) in open {
            self.emit_text(out, &native, kind, started, &text, true, None);
        }
        let tools: Vec<String> = self.tools.keys().cloned().collect();
        for id in tools {
            let ended = match end {
                End::Completed => "completed",
                _ => "interrupted",
            };
            self.tool(out, &id, ended, &Value::Null);
        }
    }

    /// Ends the turn (`finishTurn`) and returns its end, which goes out after
    /// what says so of its thread. A subagent's turn has none.
    pub fn finish(
        mut self,
        out: &mut Out,
        end: End,
        disposition: Disposition,
        kept: Option<Vec<RuntimeRequestId>>,
    ) -> Option<AdapterEvent> {
        let status = end.status();
        if self.run.is_none() {
            let asked = self
                .record
                .get("nativeTurnRef")
                .cloned()
                .unwrap_or_default();
            out.node(self.root_turn(&asked, status, Some(out.now)));
        }
        let failure = match &end {
            End::Failed(failure) => Some((**failure).clone()),
            _ => None,
        };
        let compaction = match end {
            End::Failed(_) => "failed",
            _ => "interrupted",
        };
        self.emit_compaction(out, compaction, None);
        self.emit_retry(out, status, failure.as_ref());
        let mut fields = self.record.clone();
        fields.insert("status".to_owned(), json!(status));
        fields.insert("completedAt".to_owned(), json!(out.now));
        let dropped = matches!(end, End::Interrupted) && self.unsent;
        if dropped {
            fields.insert("promptDropped".to_owned(), true.into());
        }
        fields.insert("turnTokenUsage".to_owned(), self.turn_usage(status));
        if let Some(step) = &self.last_step {
            let usage = self.step_usage(step, out.now);
            fields.insert("tokenUsage".to_owned(), usage);
        }
        self.send_with(out, fields, kept.clone());
        self.run.as_ref()?;
        let terminal = match failure {
            Some(failure) => {
                let ordinal = self.ordinal(&self.failure_key());
                TerminalStatus::Failed(Box::new(TurnFailure {
                    failure,
                    item_ordinal: ordinal,
                    item_id: None,
                    rate_limited: None,
                    model_cooldown: None,
                    retry: self.retry.as_ref().map(|it| it.retry.clone()),
                    retry_started_at: self.retry.as_ref().map(|it| it.started),
                    child_turns_continue: false,
                }))
            }
            None if matches!(end, End::Interrupted) => TerminalStatus::Interrupted { reason: None },
            None => TerminalStatus::Completed { reason: None },
        };
        Some(AdapterEvent::TurnTerminal {
            provider_thread: self.planned_thread.clone(),
            turn: self.id.clone(),
            run_ordinal: self.run_ordinal,
            status: terminal,
            disposition,
            prompt_dropped: dropped,
            retained_requests: kept,
        })
    }

    /// `onTurnEvent`: what the event says of the running turn. An end of the
    /// execution is returned for the caller to finish the turn with.
    pub fn event(&mut self, out: &mut Out, kind: &str, data: &Value, created: i64) -> Option<End> {
        // OpenCode sends nothing when a retry goes through; output marks it.
        if self.retry.is_some()
            && matches!(
                kind,
                "session.text.started" | "session.reasoning.started" | "session.tool.input.started"
            )
        {
            self.retried(out);
        }
        let id = data["id"].as_str().unwrap_or_default();
        match kind {
            "session.text.started" | "session.text.delta" | "session.text.ended" => {
                self.text(out, "text", data, kind.ends_with("ended"));
            }
            "session.reasoning.started" | "session.reasoning.delta" | "session.reasoning.ended" => {
                self.text(out, "reasoning", data, kind.ends_with("ended"));
            }
            "session.tool.input.started" => {
                self.closing = None;
                let name = data["name"].as_str().unwrap_or_default();
                if name != "question" && name != "subagent" {
                    self.tools.insert(
                        id.to_owned(),
                        Running {
                            name: stored_label(name).into_owned(),
                            input: json!({}),
                            started: Some(out.now),
                            can_background: false,
                        },
                    );
                    self.tool(out, id, "running", &Value::Null);
                }
            }
            "session.tool.called" => {
                if let Some(tool) = self.tools.get_mut(id) {
                    tool.input = data["input"].clone();
                    tool.can_background = tool.name == "shell" && tool.input["background"] != true;
                }
                self.tool(out, id, "running", &Value::Null);
            }
            // Of the scripts only those that run as jobs can go on by themselves.
            "session.tool.progress" => {
                if let Some(tool) = self.tools.get_mut(id).filter(|it| it.name == "execute") {
                    tool.can_background = data["metadata"]["background"] == true;
                }
            }
            "session.tool.success" => {
                self.end_call(out, id, "completed", data);
            }
            "session.tool.failed" => {
                let status = if data["error"]["type"] == "aborted" {
                    "interrupted"
                } else {
                    "failed"
                };
                self.end_call(out, id, status, data);
            }
            "session.compaction.started" => {
                let native = format!("{}:compaction:{}", self.id, self.compactions);
                self.compactions += 1;
                self.compaction = Some((native, out.now));
                self.emit_compaction(out, "running", None);
            }
            "session.compaction.ended" => {
                self.emit_compaction(out, "completed", data["text"].as_str());
            }
            "session.compaction.failed" => self.emit_compaction(out, "failed", None),
            "session.step.started" => {
                self.started_steps += 1;
                let model = &data["model"];
                if let (Some(provider), Some(id)) =
                    (model["providerID"].as_str(), model["id"].as_str())
                {
                    self.models.insert(format!("{provider}/{id}"));
                }
            }
            "session.step.ended" | "session.step.failed" => {
                let tokens = &data["tokens"];
                if tokens.is_object() {
                    let count = |value: &Value| value.as_i64().unwrap_or(0);
                    self.steps += 1;
                    let read = count(&tokens["cache"]["read"]);
                    let write = count(&tokens["cache"]["write"]);
                    self.usage.input += count(&tokens["input"]) + read + write;
                    self.usage.cached += read;
                    self.usage.cache_write += write;
                    self.usage.output += count(&tokens["output"]) + count(&tokens["reasoning"]);
                    self.usage.reasoning += count(&tokens["reasoning"]);
                    self.last_step = Some(tokens.clone());
                    let mut fields = self.record.clone();
                    let usage = self.step_usage(tokens, out.now);
                    fields.insert("tokenUsage".to_owned(), usage);
                    self.send(out, fields);
                }
            }
            "session.retry.scheduled" => {
                let delay = data["at"].as_i64().unwrap_or(created) - created;
                self.retries(out, data, delay);
            }
            "session.execution.succeeded" => {
                return Some(if self.interrupted {
                    End::Interrupted
                } else {
                    End::Completed
                });
            }
            "session.execution.interrupted" => return Some(End::Interrupted),
            "session.execution.failed" => {
                return Some(End::Failed(Box::new(failure_of(&data["error"], None))));
            }
            _ => {}
        }
        None
    }
}

/// The failure an event's `error` names.
fn failure_of(error: &Value, retryable: Option<bool>) -> ProviderFailure {
    let message = error["message"].as_str();
    let status = error["status"].as_i64();
    let body = error["response"]["body"].as_str();
    let shown = events::readable(message, status, body);
    let kind = error["type"].as_str();
    let raw = message.unwrap_or_default();
    let limited = (kind == Some("provider.quota") && status != Some(402))
        || kind == Some("provider.rate-limit")
        || events::is_usage_limit(raw);
    let resets = events::reset_at(raw);
    provider_failure(FailureInput {
        message: shown.as_deref(),
        class: Some(if limited {
            FailureClass::UsageLimit
        } else {
            FailureClass::ProviderError
        }),
        code: kind,
        retryable,
        reset_at: resets.as_deref(),
        ..FailureInput::default()
    })
}

/// A question or permission that waits for the user.
pub(crate) struct Pending {
    pub id: RuntimeRequestId,
    /// OpenCode's session that asked.
    pub session: String,
    /// The turn that shows it, and that turn's thread.
    pub turn: ProviderTurnId,
    thread: ThreadId,
    pub native: Native,
    pub answering: bool,
    request: Value,
    node: Value,
    item: Value,
}

pub(crate) enum Native {
    Permission {
        id: String,
        /// The tool call that asks.
        source: Option<String>,
        action: String,
        resources: Vec<String>,
        save: Vec<String>,
    },
    Form {
        id: String,
        form: Value,
    },
}

impl Native {
    pub fn id(&self) -> &str {
        match self {
            Self::Permission { id, .. } | Self::Form { id, .. } => id,
        }
    }
}

impl Pending {
    /// `showRequest`: the node, the item and the request, in that order.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        turn: &Place,
        out: &mut Out,
        session: &str,
        provider_session: &ProviderSessionId,
        native: Native,
        questions: Vec<Value>,
        uuid: &str,
        tool: Option<&str>,
    ) -> Option<Self> {
        let native_id = native.id().to_owned();
        let id = talia_prims::ids::runtime_request(
            out.driver().as_str(),
            Some(turn.id.as_str()),
            Some(&native_id),
            uuid,
        );
        let id = RuntimeRequestId::try_from(id).ok()?;
        let (kind, body) = match &native {
            Native::Permission {
                action,
                resources,
                save,
                ..
            } => (
                "approval_request",
                Some((action.clone(), resources.clone(), save.clone())),
            ),
            Native::Form { .. } => ("user_input_request", None),
        };
        let request_kind = body
            .as_ref()
            .map(|(action, _, _)| request_kind(action, tool));
        let now = out.now;
        let node_id = derive::approval_node(&id);
        let request = json!({
            "id": id,
            "nodeId": node_id,
            "providerTurnId": turn.id,
            "nativeRequestRef": out.native_ref(&native_id, "strong"),
            "kind": request_kind.unwrap_or("user_input"),
            "status": "pending",
            "responseCapability": {"type": "live", "providerSessionId": provider_session},
            "createdAt": now,
            "resolvedAt": null,
        });
        let node = json!({
            "id": node_id,
            "threadId": turn.thread,
            "runId": turn.run,
            "parentNodeId": turn.root,
            "rootNodeId": turn.root,
            "kind": kind,
            "status": "waiting",
            "countsForRun": false,
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": out.native_ref(&native_id, "strong"),
            "runtimeRequestId": id,
            "checkpointScopeId": null,
            "startedAt": now,
            "completedAt": null,
        });
        let mut item = json!({
            "id": derive::approval_turn_item(&id),
            "threadId": turn.thread,
            "runId": turn.run,
            "nodeId": node_id,
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": out.native_ref(&native_id, "strong"),
            "parentItemId": null,
            "ordinal": turn.ordinal(&native_id),
            "status": "waiting",
            "startedAt": now,
            "completedAt": null,
            "updatedAt": now,
            "requestId": id,
        });
        match body {
            Some((action, resources, save)) => {
                let prompt = if resources.is_empty() {
                    action.clone()
                } else {
                    resources.join("\n")
                };
                let mut options = vec![
                    json!({"decision": "cancel", "label": "Cancel"}),
                    json!({"decision": "decline", "label": "Decline"}),
                ];
                if !save.is_empty() {
                    let label = if save.iter().all(|pattern| pattern == "*") {
                        format!("Allow every {action} request this session")
                    } else {
                        format!("Allow {} this session", save.join(", "))
                    };
                    options.push(json!({"decision": "acceptForSession", "label": label}));
                }
                options.push(json!({"decision": "accept", "label": "Approve"}));
                item["title"] = action.into();
                item["type"] = "approval_request".into();
                item["requestKind"] = json!(request_kind);
                item["prompt"] = prompt.into();
                item["options"] = Value::Array(options);
            }
            None => {
                item["title"] = "User input".into();
                item["type"] = "user_input_request".into();
                item["questions"] = Value::Array(questions);
            }
        }
        out.node(node.clone());
        out.item(item.clone());
        let read: RuntimeRequest = record(out.driver(), request.clone())
            .map_err(|error| tracing::error!(%error, "dropped a question of OpenCode"))
            .ok()?;
        // An answer can come as soon as the question is out.
        out.push(AdapterEvent::RuntimeRequestUpdated {
            thread: Some(turn.thread.clone()),
            request: Box::new(read),
        });
        Some(Self {
            id,
            session: session.to_owned(),
            turn: turn.id.clone(),
            thread: turn.thread.clone(),
            native,
            answering: false,
            request,
            node,
            item,
        })
    }

    /// `settleRequest`: the question is over without talia's answer.
    pub fn settle(&self, out: &mut Out, status: &str) {
        let now = json!(out.now);
        let shown = if status == "resolved" {
            "completed"
        } else {
            "cancelled"
        };
        let mut request = self.request.clone();
        request["status"] = status.into();
        request["resolvedAt"] = now.clone();
        if let Ok(request) = record::<RuntimeRequest>(out.driver(), request) {
            out.push(AdapterEvent::RuntimeRequestUpdated {
                thread: Some(self.thread.clone()),
                request: Box::new(request),
            });
        }
        let mut node = self.node.clone();
        node["status"] = shown.into();
        node["completedAt"] = now.clone();
        out.node(node);
        let mut item = self.item.clone();
        item["status"] = shown.into();
        item["completedAt"] = now.clone();
        item["updatedAt"] = now;
        out.item(item);
    }
}
