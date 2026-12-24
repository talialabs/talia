//! A running turn (`ActiveAcpTurn`): what the agent said so far and the
//! records made of it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_model::*;
use talia_provider::failure::{FailurePlace, retry_item};
use talia_provider::{AdapterEvent, McpSessions, StartTurn};
use tokio_util::sync::CancellationToken;

use super::background::Held;
use super::emit::Emit;
use super::recovery::{Recovery, Shown};
use super::subagents::Subagent;
use super::text::Texts;
use crate::flavor::CancelCheck;
use crate::flavor::{SteerBoundary, SubagentReport};
use crate::item;
use crate::js::{Object, object};
use crate::model::{
    CallStatus, McpIdentity, ToolCall, command_identity, mcp_identity, merge_tool_call,
    visible_output_changed,
};
use crate::update::Plan;

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    Completed,
    Interrupted,
    Cancelled,
    Failed,
}

impl Ending {
    pub fn name(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

/// A message sent into the turn that the agent may not have read.
#[derive(Debug, Clone)]
pub(crate) struct PendingSteer {
    pub message: MessageId,
    pub announced: bool,
    pub sent: bool,
}

pub(crate) struct PlanState {
    pub id: PlanId,
    started: Timestamp,
    native: String,
    ordinal: i64,
    run: RunId,
    root: NodeId,
    provider_thread: ProviderThreadId,
    provider_turn: ProviderTurnId,
    latest: Option<Value>,
}

pub(crate) struct Turn {
    pub input: StartTurn,
    pub id: ProviderTurnId,
    /// The native session.
    pub session: String,
    /// `<session>:turn:<ordinal>`
    pub native: String,
    pub started: Timestamp,
    ordinals: HashMap<String, i64>,
    pub texts: Texts,
    /// The content of the prompt the turn was started with.
    pub outgoing: Option<Value>,
    /// The message the agent said that prompt back as.
    echoed: Option<String>,
    pub tools: IndexMap<String, ToolCall>,
    /// The to-do list that has no name (`context.plans`).
    pub own_plan: Option<PlanState>,
    pub subagents: IndexMap<String, Subagent>,
    /// Its subagents work on after it (`Flavor::subagents_outlive_turns`).
    pub subagents_outlive: bool,
    /// Stop, or the loss of what ran them, ends them with the turn.
    pub subagents_end: bool,
    /// It failed as the agent says, so what they say is still read after it.
    pub subagents_heard: bool,
    /// The turn before it left a subagent at work.
    pub inherited_subagents: bool,
    /// The calls that are shown as the subagent they are about.
    subagent_calls: HashSet<String>,
    /// How the agent says that a call was cancelled.
    pub cancel_check: Option<CancelCheck>,
    /// The calls it said so of while the turn was being stopped.
    stopped_calls: HashSet<String>,
    /// The command lines of the terminals a call showed last
    /// (`embeddedTerminalCommands`).
    pub terminal_commands: HashMap<String, Vec<String>>,
    tool_started: HashMap<String, Timestamp>,
    skipped: HashMap<String, usize>,
    pub interrupted: bool,
    /// It is over and did not complete, which counts where it is kept for its
    /// children.
    pub cut_short: bool,
    /// What holds the turn once its prompt is answered.
    pub held: Held,
    pub usage: Option<Object>,
    /// How many prompts were sent, and how many said what they used.
    pub prompts: usize,
    pub counted_prompts: usize,
    /// The newest prompt, and whether its answer was dealt with.
    pub newest: Option<(i64, CancellationToken)>,
    pub steers: Vec<PendingSteer>,
    /// Whether the agent showed that it runs the prompt, when that was sent
    /// and the app's notes it carried.
    pub running: bool,
    pub posted: i64,
    pub offered: HashMap<String, String>,
    /// The agent's own id for the prompt (`TurnFork::native_turn`).
    pub native_prompt: Option<String>,
    pub boundary: Option<Box<dyn SteerBoundary>>,
    /// The step before a steer is over; holds the reply it ended with.
    pub completed_step: Option<Option<String>>,
    /// Finished messages, for the snapshot of the thread.
    pub messages: Vec<Message>,
    /// The request the agent says it is making again.
    pub retry: Option<Retry>,
    /// The native thread cannot take another turn.
    pub broken: bool,
    /// The model that did the work, by the agent's record.
    pub executed_model: Option<String>,
    /// The answers of the server's own tools the turn's calls take.
    recovery: Recovery,
}

#[derive(Clone)]
pub(crate) struct Retry {
    pub failure: ProviderFailure,
    pub retry: ProviderRetry,
    pub started: Timestamp,
}

/// `TOOL_UPDATE_PERSIST_EVERY`
const SHOW_EVERY: usize = 10;

pub(super) fn status_name(status: Option<CallStatus>) -> &'static str {
    match status {
        Some(CallStatus::Completed) => "completed",
        Some(CallStatus::Failed) => "failed",
        Some(CallStatus::Pending) => "pending",
        Some(CallStatus::RequiresAction) => "waiting",
        Some(CallStatus::InProgress) | None => "running",
    }
}

/// `shouldPersistToolUpdate`, with how many updates were not shown so far.
pub(super) fn shows(
    skipped: &mut usize,
    previous: Option<&ToolCall>,
    next: &ToolCall,
    reported: Option<CallStatus>,
) -> bool {
    let shows = reported.is_some_and(CallStatus::is_terminal)
        || previous.is_none_or(|previous| {
            previous.status != next.status
                || previous.title != next.title
                || visible_output_changed(previous, next)
        })
        || *skipped + 1 >= SHOW_EVERY;
    *skipped = if shows { 0 } else { *skipped + 1 };
    shows
}

impl Turn {
    /// Whether a message of the user is the turn's own prompt said back, which
    /// an agent of version 2 does under an id of its own.
    pub fn is_echo(&mut self, message_id: &str, content: &Value) -> bool {
        if self.echoed.is_none() && self.outgoing.as_ref() == Some(content) {
            self.echoed = Some(message_id.to_owned());
        }
        self.echoed.as_deref() == Some(message_id)
    }

    /// `emitProviderRetry`: the row while the agent tries again, and after.
    pub fn show_retry(&mut self, emit: &mut Emit<'_>, status: ItemStatus) {
        let Some(state) = self.retry.clone() else {
            return;
        };
        let ordinal = self.ordinal(&format!("terminal-failure:{}", self.id));
        let place = FailurePlace {
            id: None,
            driver: emit.names.driver.clone(),
            thread: self.input.thread_id.clone(),
            run: Some(self.input.run_id.clone()),
            node: Some(self.input.root_node_id.clone()),
            provider_thread: self.input.provider_thread.id.clone(),
            provider_turn: self.id.clone(),
            ordinal: u64::try_from(ordinal).unwrap_or(0),
        };
        let now = emit.now;
        let item = retry_item(
            place,
            state.failure,
            state.retry,
            status,
            state.started,
            now,
        );
        emit.out.push(AdapterEvent::TurnItemUpdated {
            item: Box::new(item),
            rate_limited: None,
            retry_model: None,
            session_scoped: false,
        });
        if status != ItemStatus::Running {
            self.retry = None;
        }
    }

    /// Drops what the turn showed itself: what is kept of it for children
    /// writes on their cards alone, and is no larger than those.
    pub(super) fn keep_cards_only(&mut self, cards: &HashSet<String>) {
        self.subagents.retain(|task, _| cards.contains(task));
        self.tools = IndexMap::new();
        self.messages = Vec::new();
        self.texts = Texts::default();
        self.own_plan = None;
        self.outgoing = None;
        self.input.message.text = String::new();
        self.input.message.attachments = Vec::new();
        self.input.app_context = Vec::new();
        self.input.agent_feedback = None;
        self.terminal_commands = HashMap::new();
        self.tool_started = HashMap::new();
        self.skipped = HashMap::new();
        self.subagent_calls = HashSet::new();
        self.stopped_calls = HashSet::new();
        self.offered = HashMap::new();
        self.steers = Vec::new();
        self.boundary = None;
        self.completed_step = None;
    }

    pub fn new(
        input: StartTurn,
        id: ProviderTurnId,
        session: String,
        started: Timestamp,
        boundary: Option<Box<dyn SteerBoundary>>,
        mcp: Arc<McpSessions>,
    ) -> Self {
        Self {
            recovery: Recovery::new(mcp, input.thread_id.clone()),
            native: native_turn(&session, input.provider_turn_ordinal),
            input,
            id,
            session,
            started,
            ordinals: HashMap::new(),
            texts: Texts::default(),
            outgoing: None,
            echoed: None,
            tools: IndexMap::new(),
            subagents: IndexMap::new(),
            subagents_outlive: false,
            subagents_end: false,
            subagents_heard: false,
            inherited_subagents: false,
            cut_short: false,
            subagent_calls: HashSet::new(),
            own_plan: None,
            cancel_check: None,
            running: false,
            posted: 0,
            offered: HashMap::new(),
            native_prompt: None,
            stopped_calls: HashSet::new(),
            terminal_commands: HashMap::new(),
            tool_started: HashMap::new(),
            skipped: HashMap::new(),
            interrupted: false,
            held: Held::default(),
            usage: None,
            prompts: 0,
            counted_prompts: 0,
            newest: None,
            steers: Vec::new(),
            boundary,
            completed_step: None,
            messages: Vec::new(),
            retry: None,
            broken: false,
            executed_model: None,
        }
    }

    /// The place of an item in the timeline; the same for all its updates.
    pub fn ordinal(&mut self, native: &str) -> i64 {
        let next = i64::try_from(self.ordinals.len()).unwrap_or(i64::MAX);
        let next = self.input.provider_turn_ordinal * 100 + next + 1;
        *self.ordinals.entry(native.to_owned()).or_insert(next)
    }

    /// Takes note of an update in which the agent says that the call was
    /// cancelled, before [`Self::tool`] takes it in.
    pub fn cancelled(&mut self, incoming: &ToolCall) {
        let before = self.tools.get(&incoming.id);
        let over = before.is_some_and(|call| {
            matches!(
                status_name(call.status),
                "completed" | "failed" | "interrupted"
            )
        });
        if self.interrupted && incoming.status == Some(CallStatus::Failed) && !over {
            self.stopped_calls.insert(incoming.id.clone());
        }
    }

    /// Keeps a call that tells of a subagent of an earlier turn, so that what
    /// is said of it later is read with it. It has no row.
    pub fn keep_subagent_call(&mut self, call: ToolCall) {
        self.subagent_calls.insert(call.id.clone());
        self.tools.insert(call.id.clone(), call);
    }

    /// What the commands in the terminals of a call say it is.
    fn embedded(&self, call: &str) -> Option<McpIdentity> {
        let lines = self.terminal_commands.get(call)?;
        lines.iter().find_map(|line| command_identity(line))
    }

    /// Takes in an update of a tool call (`emitTool`). `forced` is the state it
    /// is shown in when that is not the agent's word.
    pub fn tool(
        &mut self,
        emit: &mut Emit<'_>,
        incoming: &ToolCall,
        forced: Option<&'static str>,
        normalize: impl FnOnce(ToolCall) -> ToolCall,
        subagent: impl FnOnce(&ToolCall) -> Option<SubagentReport>,
        usage: &mut Option<Value>,
    ) {
        let previous = self.tools.get(&incoming.id).cloned();
        let merged = merge_tool_call(previous.as_ref(), incoming);
        let reported = merged.status;
        let call = normalize(merged);
        self.tools.insert(call.id.clone(), call.clone());
        if let Some(report) = subagent(&call) {
            self.subagent_calls.insert(call.id.clone());
            self.subagent(emit, report);
            return;
        }
        self.subagent_calls.remove(&call.id);
        if forced.is_none() && !self.shows(previous.as_ref(), &call, reported) {
            return;
        }
        // Some agents answer Stop by failing what was running.
        let failed = call.status == Some(CallStatus::Failed);
        let stopped = match self.cancel_check {
            Some(_) => failed && self.stopped_calls.contains(&call.id),
            None => failed && self.interrupted,
        };
        let status = forced
            .or(stopped.then_some("interrupted"))
            .unwrap_or_else(|| status_name(call.status));
        let native = format!("{}:tool:{}", self.session, call.id);
        if !self.ordinals.contains_key(&native) {
            self.close_texts_for_tool(emit);
        }
        let ordinal = self.ordinal(&native);
        let node = emit.names.node(&native);
        let native_ref = emit.names.native(&call.id, "strong");
        let started = *self.tool_started.entry(call.id.clone()).or_insert(emit.now);
        let over = matches!(status, "completed" | "failed" | "interrupted");
        let completed = over.then_some(emit.now);
        emit.node(json!({
            "id": node,
            "threadId": self.input.thread_id,
            "runId": self.input.run_id,
            "parentNodeId": self.input.root_node_id,
            "rootNodeId": self.input.root_node_id,
            "kind": "tool_call",
            "status": if status == "pending" { "running" } else { status },
            "countsForRun": true,
            "providerThreadId": self.input.provider_thread.id,
            "providerTurnId": self.id,
            "nativeItemRef": native_ref,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": started,
            "completedAt": completed,
        }));
        let mut item = json!({
            "id": emit.names.item(&native),
            "threadId": self.input.thread_id,
            "runId": self.input.run_id,
            "nodeId": node,
            "providerThreadId": self.input.provider_thread.id,
            "providerTurnId": self.id,
            "nativeItemRef": native_ref,
            "parentItemId": null,
            "ordinal": ordinal,
            "status": status,
            "title": call.title,
            "startedAt": started,
            "completedAt": completed,
            "updatedAt": emit.now,
        });
        let fields = if call.id.starts_with("acp-compaction:") {
            self.compaction_fields(emit, &call, status, usage)
        } else if let Some(identity) = mcp_identity(&call).or_else(|| self.embedded(&call.id)) {
            let replaced = self.recovery.output(
                &identity,
                &Shown {
                    call: &call,
                    previous: previous.as_ref(),
                    status,
                    from_agent: forced.is_none(),
                },
            );
            let mut fields = item::mcp_fields(&call, &identity);
            if let Some(replaced) = replaced {
                if replaced.keep
                    && let Some(kept) = self.tools.get_mut(&call.id)
                {
                    let output = replaced.output.clone();
                    kept.data.insert("rawOutput".to_owned(), output);
                }
                fields.insert("output".to_owned(), replaced.output);
            }
            fields
        } else {
            let cwd = self.input.runtime_policy.cwd.clone().unwrap_or_default();
            item::fields(&call, status, |path| {
                std::path::Path::new(&cwd).join(path).is_file()
            })
        };
        if let Value::Object(item) = &mut item {
            item.extend(fields);
        }
        emit.item(item);
    }

    /// The item of a `/compact` turn whose agent told nothing of compacting.
    /// `false` when it told.
    pub fn compacted(&mut self, emit: &mut Emit<'_>) -> bool {
        if self
            .tools
            .keys()
            .any(|id| id.starts_with("acp-compaction:"))
        {
            return false;
        }
        let native = format!("{}:compaction", self.native);
        let ordinal = self.ordinal(&native);
        // Upstream names this row without the instance, unlike the others.
        let id = derive::turn_item_from_provider_item(&emit.names.driver, &native);
        emit.item(json!({
            "id": id,
            "threadId": self.input.thread_id,
            "runId": self.input.run_id,
            "nodeId": self.input.root_node_id,
            "providerThreadId": self.input.provider_thread.id,
            "providerTurnId": self.id,
            "nativeItemRef": emit.names.native(&native, "weak"),
            "parentItemId": null,
            "ordinal": ordinal,
            "type": "compaction",
            "driver": emit.names.driver,
            "status": "completed",
            "title": "Context compacted",
            "startedAt": self.started,
            "completedAt": emit.now,
            "updatedAt": emit.now,
        }));
        true
    }

    fn compaction_fields(
        &self,
        emit: &Emit<'_>,
        call: &ToolCall,
        status: &str,
        usage: &mut Option<Value>,
    ) -> Object {
        let error = call
            .data
            .get("compactionError")
            .filter(|_| status == "failed");
        let summary = error
            .and_then(item::any_text)
            .filter(|text| !text.is_empty())
            .or_else(|| call.data.get("rawOutput").and_then(item::any_text));
        let mut item = Object::new();
        item.insert("type".to_owned(), json!("compaction"));
        item.insert("driver".to_owned(), json!(emit.names.driver));
        crate::js::put(&mut item, "summary", summary);
        let before = usage.as_ref().and_then(|usage| usage.get("usedTokens"));
        crate::js::put(&mut item, "beforeTokenCount", before.cloned());
        if status == "completed" {
            *usage = None;
        }
        item
    }

    /// Whether an update changes what is seen (`shouldPersistToolUpdate`).
    fn shows(
        &mut self,
        previous: Option<&ToolCall>,
        next: &ToolCall,
        reported: Option<CallStatus>,
    ) -> bool {
        let skipped = self.skipped.entry(next.id.clone()).or_insert(0);
        shows(skipped, previous, next, reported)
    }

    /// Whether the call is shown as the subagent it is about.
    pub fn is_subagent_call(&self, call: &str) -> bool {
        self.subagent_calls.contains(call)
    }

    /// Reads the open calls that are shown as subagents once more, which
    /// writes on their cards what the subagents have said so far. Nothing is
    /// ended by it (`terminalizeOpenRunOwnedItems`, whose `emitTool` takes such
    /// a call for what it says of its subagent).
    pub fn restate_subagent_calls(
        &mut self,
        emit: &mut Emit<'_>,
        read: impl Fn(&ToolCall) -> Option<SubagentReport>,
    ) {
        let open = |call: &&ToolCall| {
            let status = status_name(call.status);
            matches!(status, "pending" | "running" | "waiting")
        };
        let calls = self.tools.values().filter(open);
        let calls = calls.filter(|call| self.subagent_calls.contains(&call.id));
        // One of an earlier turn has its card there, not here.
        let own = |report: &SubagentReport| self.subagents.values().any(|it| it.is_of(report));
        let reports: Vec<SubagentReport> = calls.filter_map(read).filter(own).collect();
        for report in reports {
            self.subagent(emit, report);
        }
    }

    /// Ends the calls the agent left open.
    pub fn end_tools(&mut self, emit: &mut Emit<'_>, status: &'static str, unstarted_only: bool) {
        let open = |call: &&ToolCall| match status_name(call.status) {
            "pending" => true,
            "running" => !unstarted_only,
            "waiting" => status == "interrupted",
            _ => false,
        };
        let calls = self.tools.values().filter(open);
        let calls = calls.filter(|call| !self.subagent_calls.contains(&call.id));
        // A command that was given up runs on.
        let calls = calls.filter(|call| !self.held.given_up.contains(&call.id));
        let calls: Vec<ToolCall> = calls.cloned().collect();
        for call in calls {
            self.tool(emit, &call, Some(status), |call| call, |_| None, &mut None);
        }
    }

    /// `emitNotice`
    pub fn notice(
        &mut self,
        emit: &mut Emit<'_>,
        severity: &str,
        title: &str,
        description: Option<&str>,
    ) {
        let native = format!("{}:notice:{}", self.native, self.ordinals.len());
        let ordinal = self.ordinal(&native);
        let level = if matches!(severity, "warning" | "error") {
            severity
        } else {
            "info"
        };
        let message =
            description.map_or_else(|| title.to_owned(), |more| format!("{title}\n\n{more}"));
        emit.item(json!({
            "id": emit.names.item(&native),
            "threadId": self.input.thread_id,
            "runId": self.input.run_id,
            "nodeId": self.input.root_node_id,
            "providerThreadId": self.input.provider_thread.id,
            "providerTurnId": self.id,
            "nativeItemRef": emit.names.native(&native, "weak"),
            "parentItemId": null,
            "ordinal": ordinal,
            "type": "system_notice",
            "status": "completed",
            "level": level,
            "title": title,
            "message": message,
            "startedAt": emit.now,
            "completedAt": emit.now,
            "updatedAt": emit.now,
        }));
    }

    /// `emitPlan`; `state` is the plan's entry among the known ones.
    pub fn plan(
        &mut self,
        emit: &mut Emit<'_>,
        native_plan: &str,
        plan: &Plan,
        existing: Option<PlanState>,
        new_id: impl FnOnce() -> PlanId,
    ) -> Option<PlanState> {
        self.close_texts(emit);
        if matches!(plan, Plan::Removed) && existing.is_none() {
            return None;
        }
        let mut state = existing.unwrap_or_else(|| {
            let plan = talia_prims::js::encode_uri_component(native_plan);
            let plan = plan.unwrap_or_else(|_| native_plan.to_owned());
            let native = format!("{}:plan:{plan}", self.native);
            PlanState {
                id: new_id(),
                started: emit.now,
                ordinal: self.ordinal(&native),
                native,
                run: self.input.run_id.clone(),
                root: self.input.root_node_id.clone(),
                provider_thread: self.input.provider_thread.id.clone(),
                provider_turn: self.id.clone(),
                latest: None,
            }
        });
        let node = emit.names.node(&state.native);
        let mut record = json!({
            "id": state.id,
            "threadId": self.input.thread_id,
            "runId": state.run,
            "nodeId": node,
        });
        match plan {
            Plan::Removed => {
                let Some(latest) = &state.latest else {
                    return Some(state);
                };
                record = latest.clone();
                record["status"] = json!("superseded");
            }
            Plan::Items(items) => {
                let steps: Vec<Value> = items
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, status))| *status != "cancelled")
                    .map(|(index, (step, status))| {
                        let status = if *status == "inProgress" { "running" } else { status };
                        json!({"id": format!("acp-step-{}", index + 1), "text": step, "status": status})
                    })
                    .collect();
                let done =
                    !items.is_empty() && steps.iter().all(|step| step["status"] == "completed");
                record["status"] = json!(if done { "completed" } else { "active" });
                record["kind"] = json!("todo_list");
                record["steps"] = Value::Array(steps);
            }
            Plan::Markdown(_) | Plan::File(_) | Plan::Unknown(_) => {
                record["status"] = json!("active");
                record["kind"] = json!("proposed_plan");
                record["markdown"] = json!(match plan {
                    Plan::Markdown(text) => text.clone(),
                    Plan::File(uri) => format!("Plan file: {uri}"),
                    Plan::Unknown(kind) => format!("[Unsupported ACP plan content: {kind}]"),
                    Plan::Items(_) | Plan::Removed => String::new(),
                });
            }
        }
        state.latest = Some(record.clone());
        let done = matches!(record["status"].as_str(), Some("completed" | "superseded"));
        let todo = record["kind"] == "todo_list";
        let status = if done { "completed" } else { "running" };
        let completed = done.then_some(emit.now);
        let native = emit.names.native(&state.native, "weak");
        emit.node(json!({
            "id": node,
            "threadId": self.input.thread_id,
            "runId": state.run,
            "parentNodeId": state.root,
            "rootNodeId": state.root,
            "kind": if todo { "todo_list" } else { "plan" },
            "status": status,
            "countsForRun": false,
            "providerThreadId": state.provider_thread,
            "providerTurnId": state.provider_turn,
            "nativeItemRef": native,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": state.started,
            "completedAt": completed,
        }));
        emit.plan(record.clone());
        let mut item = json!({
            "id": emit.names.item(&state.native),
            "threadId": self.input.thread_id,
            "runId": state.run,
            "nodeId": node,
            "providerThreadId": state.provider_thread,
            "providerTurnId": state.provider_turn,
            "nativeItemRef": native,
            "parentItemId": null,
            "ordinal": state.ordinal,
            "status": status,
            "title": null,
            "startedAt": state.started,
            "completedAt": completed,
            "updatedAt": emit.now,
            "type": if todo { "todo_list" } else { "proposed_plan" },
            "planId": state.id,
        });
        if todo {
            item["steps"] = record["steps"].clone();
        } else {
            item["markdown"] = record["markdown"].clone();
            item["streaming"] = json!(!done);
        }
        emit.item(item);
        Some(state)
    }

    /// Adds what one prompt used (`addAcpUsage`).
    pub fn add_usage(&mut self, usage: Option<&Value>) {
        let Some(usage) = object(usage) else { return };
        self.counted_prompts += 1;
        let Some(total) = &mut self.usage else {
            self.usage = Some(usage.clone());
            return;
        };
        for key in [
            "totalTokens",
            "inputTokens",
            "outputTokens",
            "thoughtTokens",
            "cachedReadTokens",
            "cachedWriteTokens",
        ] {
            let of = |usage: &Object| usage.get(key).and_then(Value::as_i64);
            if let (left, Some(right)) = (of(total), of(usage)) {
                total.insert(key.to_owned(), json!(left.unwrap_or(0) + right));
            }
        }
    }

    /// `providerTurnPayload`
    pub fn record(
        &self,
        names: &super::emit::Names,
        ending: Option<(Ending, Timestamp)>,
        gemini: bool,
    ) -> Value {
        let mut turn = json!({
            "id": self.id,
            "providerThreadId": self.input.provider_thread.id,
            "nodeId": self.input.root_node_id,
            "runAttemptId": self.input.attempt_id,
            "nativeTurnRef": match &self.native_prompt {
                Some(prompt) => names.native(prompt, "strong"),
                None => names.native(&self.native, "weak"),
            },
            "ordinal": self.input.provider_turn_ordinal,
            "status": ending.map_or("running", |(ending, _)| ending.name()),
            "startedAt": self.started,
            "completedAt": ending.map(|(_, at)| at),
        });
        if let Some((ending, _)) = ending {
            let partial = ending != Ending::Completed || self.counted_prompts < self.prompts;
            let subagents = !self.subagents.is_empty() || self.inherited_subagents;
            turn["turnTokenUsage"] = token_usage(self.usage.as_ref(), subagents, partial, gemini);
            if let Some(model) = &self.executed_model {
                turn["model"] = json!(model);
                turn["turnTokenUsage"]["models"] = json!([model]);
            }
        }
        turn
    }
}

/// `acpPerTurnPromptUsage`
fn token_usage(usage: Option<&Object>, subagents: bool, partial: bool, gemini: bool) -> Value {
    let Some(usage) = usage else {
        return json!({"usageScope": "main_agent", "usageStatus": "unavailable", "hasSubagents": subagents});
    };
    let of = |key: &str| usage.get(key).and_then(Value::as_i64);
    let cached = of("cachedReadTokens");
    let input = of("inputTokens").unwrap_or(0) + if gemini { cached.unwrap_or(0) } else { 0 };
    let output = of("outputTokens").unwrap_or(0);
    let cached = cached.map(|tokens| tokens.min(input));
    let written = of("cachedWriteTokens").map(|tokens| tokens.min(input - cached.unwrap_or(0)));
    let mut shown = json!({
        "usageScope": "main_agent",
        "usageStatus": if partial { "partial" } else { "complete" },
        "hasSubagents": subagents,
        "inputTokens": input,
        "outputTokens": output,
    });
    for (key, tokens) in [
        ("cachedInputTokens", cached),
        ("cacheCreationTokens", written),
        (
            "reasoningTokens",
            of("thoughtTokens").map(|tokens| tokens.min(output)),
        ),
    ] {
        if let Some(tokens) = tokens {
            shown[key] = json!(tokens);
        }
    }
    shown
}

pub(crate) fn native_turn(session: &str, ordinal: i64) -> String {
    format!("{session}:turn:{ordinal}")
}
