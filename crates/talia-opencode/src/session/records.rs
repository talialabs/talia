//! The records of a turn as they are sent: what the adapter emits for each of
//! OpenCode's parts, and how a turn ends.

use serde_json::{Map, Value, json};
use talia_contracts::{
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_model::*;
use talia_provider::failure::{FailureInput, FailurePlace, provider_failure, retry_item};
use talia_provider::{AdapterEvent, Disposition, TerminalStatus, TurnFailure};

use super::{CatalogModel, Out, State, Turn, record};
use crate::tool_items::{self, File, Tool};

/// A time OpenCode gave, in milliseconds since 1970.
pub(crate) fn time(value: &Value, fallback: Timestamp) -> Timestamp {
    value
        .as_f64()
        .and_then(|millis| {
            #[allow(clippy::cast_possible_truncation)]
            Timestamp::from_epoch_millis(millis as i64)
        })
        .unwrap_or(fallback)
}

/// What a node of a turn differs in from the next.
struct NodeOf<'a> {
    id: NodeId,
    parent: &'a NodeId,
    kind: &'a str,
    status: &'a str,
    native: Value,
    request: Option<&'a RuntimeRequestId>,
    started: Timestamp,
    completed: Option<Timestamp>,
}

fn node(turn: &Turn, out: &mut Out, of: NodeOf<'_>) {
    out.node(json!({
        "id": of.id,
        "threadId": turn.thread,
        "runId": turn.run,
        "parentNodeId": of.parent,
        "rootNodeId": turn.root_node,
        "kind": of.kind,
        "status": of.status,
        "countsForRun": false,
        "providerThreadId": turn.provider_thread,
        "providerTurnId": turn.id,
        "nativeItemRef": of.native,
        "runtimeRequestId": of.request,
        "checkpointScopeId": null,
        "startedAt": of.started,
        "completedAt": of.completed,
    }));
}

/// The fields every item of a turn has.
#[allow(clippy::too_many_arguments)]
fn base(
    turn: &mut Turn,
    id: &TurnItemId,
    node: &NodeId,
    native: Value,
    ordinal_of: &str,
    status: &str,
    title: Option<&str>,
    started: Timestamp,
    completed: Option<Timestamp>,
    updated: Timestamp,
) -> Map<String, Value> {
    let ordinal = turn.ordinal(ordinal_of);
    let value = json!({
        "id": id,
        "threadId": turn.thread,
        "runId": turn.run,
        "nodeId": node,
        "providerThreadId": turn.provider_thread,
        "providerTurnId": turn.id,
        "nativeItemRef": native,
        "parentItemId": null,
        "ordinal": ordinal,
        "status": status,
        "title": title,
        "startedAt": started,
        "completedAt": completed,
        "updatedAt": updated,
    });
    match value {
        Value::Object(fields) => fields,
        _ => Map::new(),
    }
}

/// `providerTurn.updated` (`emitProviderTurn`). `window` is the model's.
pub(super) fn provider_turn(
    turn: &Turn,
    out: &mut Out,
    status: &str,
    completed: Option<Timestamp>,
    prompt_dropped: bool,
    window: Option<f64>,
) {
    let mut fields = turn_fields(turn, out, status, completed);
    if prompt_dropped {
        fields.insert("promptDropped".to_owned(), json!(true));
    }
    if let Some(at) = completed {
        let cost = turn.usage.turn(status == "completed");
        fields.insert("turnTokenUsage".to_owned(), cost);
        if let Some(usage) = turn.usage.context(window, at) {
            fields.insert("tokenUsage".to_owned(), usage);
        }
    }
    send_turn(turn, out, fields);
}

/// A running turn with the context as its last step left it
/// (`reportRunningUsage`): what a background compaction is started from.
pub(super) fn running_usage(turn: &Turn, out: &mut Out, window: Option<f64>) {
    let Some(usage) = turn.usage.context(window, out.now) else {
        return;
    };
    let mut fields = turn_fields(turn, out, "running", None);
    fields.insert("tokenUsage".to_owned(), usage);
    send_turn(turn, out, fields);
}

fn turn_fields(
    turn: &Turn,
    out: &Out,
    status: &str,
    completed: Option<Timestamp>,
) -> Map<String, Value> {
    let mut fields = turn.record.clone();
    if let Some(message) = &turn.native_user_message {
        let native = out.native_ref(message, "weak");
        fields.insert("nativeTurnRef".to_owned(), native);
    }
    fields.insert("status".to_owned(), json!(status));
    fields.insert("completedAt".to_owned(), json!(completed));
    fields
}

fn send_turn(turn: &Turn, out: &mut Out, fields: Map<String, Value>) {
    let read = record::<ProviderTurn>(out.driver(), Value::Object(fields));
    match read {
        Ok(record) => out.push(AdapterEvent::TurnUpdated {
            thread: Some(turn.thread.clone()),
            turn: Box::new(record),
            retained_requests: None,
        }),
        Err(error) => tracing::error!(%error, "dropped a provider turn of OpenCode"),
    }
}

/// The key of a turn's one row for its failure, and for the retries before it.
fn failure_key(turn: &Turn) -> String {
    format!("terminal-failure:{}", turn.id)
}

/// The row of the retry the turn is in (`emitRetry`).
pub(super) fn retry(
    turn: &mut Turn,
    out: &mut Out,
    status: &str,
    failure: Option<&ProviderFailure>,
) {
    let Some(retry) = turn.retry.clone() else {
        return;
    };
    let status = match status {
        "running" => ItemStatus::Running,
        "completed" => ItemStatus::Completed,
        "interrupted" => ItemStatus::Interrupted,
        "cancelled" => ItemStatus::Cancelled,
        _ => ItemStatus::Failed,
    };
    let key = failure_key(turn);
    let place = FailurePlace {
        id: None,
        driver: out.driver().clone(),
        thread: turn.thread.clone(),
        run: turn.run.clone(),
        node: Some(turn.root_node.clone()),
        provider_thread: turn.provider_thread.clone(),
        provider_turn: turn.id.clone(),
        ordinal: turn.ordinal(&key),
    };
    let item = retry_item(
        place,
        failure.cloned().unwrap_or(retry.failure),
        retry.retry,
        status,
        retry.started_at,
        out.now,
    );
    out.push(AdapterEvent::TurnItemUpdated {
        item: Box::new(item),
        rate_limited: None,
        retry_model: None,
        session_scoped: false,
    });
}

pub(super) fn settle_retry(turn: &mut Turn, out: &mut Out) {
    if turn.retry.is_some() {
        retry(turn, out, "completed", None);
        turn.retry = None;
    }
}

/// What the running node of a part says, which its deltas do not change.
pub(super) fn running_key(turn: &Turn, part: &Value, started: Timestamp) -> String {
    format!(
        "{}\u{0}{}\u{0}{}\u{0}{}",
        part["id"].as_str().unwrap_or_default(),
        part["type"].as_str().unwrap_or_default(),
        started.epoch_millis(),
        turn.provider_thread
    )
}

/// A `text` or `reasoning` part (`emitTextPart`).
pub(super) fn text_part(turn: &mut Turn, out: &mut Out, id: &str, force: bool) {
    let Some(part) = turn.parts.get(id).cloned() else {
        return;
    };
    let is_text = part["type"] == "text";
    if is_text && (part["ignored"] == true || part["synthetic"] == true) {
        return;
    }
    let Some(text) = part["text"].as_str().filter(|text| !text.is_empty()) else {
        return;
    };
    // Completion replays parts that may be older than the retry.
    if !force {
        settle_retry(turn, out);
    }
    let now = out.now;
    let completed_by_part = !part["time"]["end"].is_null();
    let done = force || completed_by_part;
    let started = time(&part["time"]["start"], now);
    let completed = done.then(|| time(&part["time"]["end"], now));
    let driver = out.driver().clone();
    let node_id = derive::node_from_provider_item(&driver, id);
    let item_id = derive::turn_item_from_provider_item(&driver, id);
    let status = if done { "completed" } else { "running" };
    let running = (!done).then(|| running_key(turn, &part, started));
    let root = turn.root_node.clone();
    if running.is_none() || running != turn.running_node {
        node(
            turn,
            out,
            NodeOf {
                id: node_id.clone(),
                parent: &root,
                kind: if is_text {
                    "assistant_message"
                } else {
                    "reasoning"
                },
                status,
                native: out.native_ref(id, "strong"),
                request: None,
                started,
                completed,
            },
        );
    }
    let native = out.native_ref(id, "strong");
    let mut item = base(
        turn, &item_id, &node_id, native, id, status, None, started, completed, now,
    );
    if is_text {
        let message_id = derive::message_from_provider_item(&driver, id);
        out.message(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": message_id,
            "threadId": turn.thread,
            "runId": turn.run,
            "nodeId": node_id,
            "role": "assistant",
            "text": text,
            "attachments": [],
            "streaming": !done,
            "createdAt": started,
            "updatedAt": now,
        }));
        item.insert("type".to_owned(), json!("assistant_message"));
        item.insert("messageId".to_owned(), json!(message_id));
    } else {
        item.insert("type".to_owned(), json!("reasoning"));
    }
    item.insert("text".to_owned(), json!(text));
    item.insert("streaming".to_owned(), json!(!done));
    out.item(Value::Object(item));
    turn.running_node = running;
}

/// A title only a running or completed call has.
pub(super) fn tool_title(part: &Value) -> Option<&str> {
    let state = &part["state"];
    matches!(state["status"].as_str(), Some("running" | "completed"))
        .then(|| state["title"].as_str())
        .flatten()
}

/// The status of a tool's node and item (`toolStatus`).
pub(super) fn tool_status(part: &Value) -> &'static str {
    let state = &part["state"];
    let name = part["tool"].as_str().unwrap_or_default();
    match state["status"].as_str() {
        Some("pending") => "pending",
        Some("running") => "running",
        Some("completed") if tool_items::command_failed(name, &state["metadata"]) => "failed",
        Some("completed") => "completed",
        // Stop marks running tools this way.
        _ if state["metadata"]["interrupted"] == true
            || state["error"] == "Tool execution aborted"
            || (name == "task" && state["error"] == "Task cancelled") =>
        {
            "interrupted"
        }
        _ => "failed",
    }
}

/// The servers whose tools carry their name as a prefix.
fn prefix(server: &str) -> String {
    let name: String = server
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{name}_")
}

/// Whether the tool's name may be that of an MCP server's tool.
pub(super) fn may_be_of_server(tool: &str) -> bool {
    tool != "code_search" && tool != "apply_patch" && tool.contains('_')
}

/// How an MCP server's tool is shown (`mcpToolPresentation`).
fn present(server: &str, tool: &str, title: Option<&str>) -> Map<String, Value> {
    use talia_claude_events::shared::{is_own_server, is_own_tool, normalize, words};
    let mut fields = Map::new();
    let server = normalize(server, 160);
    let tool = normalize(tool, 160);
    if let (Some(server), Some(tool)) = (&server, &tool)
        && is_own_tool(server, tool)
    {
        return fields;
    }
    let title = title
        .and_then(|title| normalize(title, 160))
        .or_else(|| server.as_ref().and(tool.as_deref()).and_then(words));
    if let Some(title) = title {
        fields.insert("title".to_owned(), json!(title));
    }
    if let Some(server) = server.filter(|server| !is_own_server(server)) {
        let name = words(&server).unwrap_or_else(|| server.clone());
        let key = format!("mcp:{}", talia_prims::js::to_lower_case(&server));
        fields.insert(
            "toolSource".to_owned(),
            json!({"key": key, "name": name, "kind": "integration"}),
        );
    }
    fields
}

/// A `tool` part (`emitToolPart`), except a subagent's call. Questions have
/// their own rows.
pub(super) fn tool_part(turn: &mut Turn, out: &mut Out, part: &Value) {
    let name = talia_agent_names::stored_label(part["tool"].as_str().unwrap_or_default());
    let name = &*name;
    let lower = talia_prims::js::to_lower_case(name);
    if lower == "question" {
        return;
    }
    let now = out.now;
    let id = part["id"].as_str().unwrap_or_default();
    let state = &part["state"];
    let status = tool_status(part);
    let kind = state["status"].as_str().unwrap_or_default();
    let started = match kind {
        "pending" => now,
        _ => time(&state["time"]["start"], now),
    };
    let ended = matches!(kind, "completed" | "error");
    let completed = ended.then(|| time(&state["time"]["end"], now));
    let driver = out.driver().clone();
    let node_id = derive::node_from_provider_item(&driver, id);
    let item_id = derive::turn_item_from_provider_item(&driver, id);
    let native = out.native_ref(id, "strong");
    let title = tool_title(part);
    let mut item = base(
        turn,
        &item_id,
        &node_id,
        native.clone(),
        id,
        status,
        title,
        started,
        completed,
        now,
    );
    let input = &state["input"];
    let output = match kind {
        "completed" => state["output"].as_str(),
        "error" => state["error"].as_str(),
        _ => None,
    };
    let files = state["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|_| kind == "completed")
        .filter_map(|file| {
            Some(File {
                url: file["url"].as_str()?,
                mime: file["mime"].as_str()?,
            })
        })
        .collect::<Vec<_>>();
    let matching = turn
        .mcp_servers
        .iter()
        .flatten()
        .filter(|server| may_be_of_server(name) && name.starts_with(&prefix(server)))
        .collect::<Vec<_>>();
    if matching.is_empty() {
        let metadata = match kind {
            "completed" => &state["metadata"],
            _ => &Value::Null,
        };
        let tool = Tool {
            name,
            input,
            output,
            metadata,
            files: &files,
        };
        tool_items::describe(&mut item, &tool);
    } else {
        item.insert("type".to_owned(), json!("dynamic_tool"));
        if let [server] = matching.as_slice() {
            let bare = &name[prefix(server).len()..];
            let shown = title.filter(|title| *title != name);
            item.extend(present(server, bare, shown));
        }
        item.insert("toolName".to_owned(), json!(name));
        item.insert("input".to_owned(), input.clone());
        if (output.is_some() || !files.is_empty())
            && let Some(value) = tool_items::output_value(output, &files)
        {
            item.insert("output".to_owned(), value);
        }
    }
    let root = turn.root_node.clone();
    node(
        turn,
        out,
        NodeOf {
            id: node_id,
            parent: &root,
            kind: "tool_call",
            status,
            native,
            request: None,
            started,
            completed,
        },
    );
    out.item(Value::Object(item));
}

/// The todo list of a turn (`emitTodo`).
pub(super) fn todo(turn: &mut Turn, out: &mut Out, native_session: &str, todos: &[Value]) {
    let Some(plan) = turn.plan.clone() else {
        return;
    };
    let now = out.now;
    let native_id = format!("{native_session}:todo:{}", turn.id);
    let driver = out.driver().clone();
    let node_id = derive::node_from_provider_item(&driver, &native_id);
    let item_id = derive::turn_item_from_provider_item(&driver, &native_id);
    // A cancelled todo is no longer work to do, and a step has no such status.
    let steps = todos
        .iter()
        .enumerate()
        .filter(|(_, todo)| todo["status"] != "cancelled")
        .map(|(index, todo)| {
            let text = todo["content"].as_str().map(talia_prims::js::trim);
            let text = text.filter(|text| !text.is_empty()).map(str::to_owned);
            json!({
                "id": format!("{native_id}:{}", index + 1),
                "text": text.unwrap_or_else(|| format!("Todo {}", index + 1)),
                "status": match todo["status"].as_str() {
                    Some("completed") => "completed",
                    Some("in_progress") => "running",
                    _ => "pending",
                },
            })
        })
        .collect::<Vec<_>>();
    let done = !todos.is_empty() && steps.iter().all(|step| step["status"] == "completed");
    let started = turn.started_at;
    let completed = done.then_some(now);
    let native = out.native_ref(&native_id, "weak");
    let root = turn.root_node.clone();
    node(
        turn,
        out,
        NodeOf {
            id: node_id.clone(),
            parent: &root,
            kind: "todo_list",
            status: if done { "completed" } else { "running" },
            native: native.clone(),
            request: None,
            started,
            completed,
        },
    );
    out.plan(json!({
        "id": plan,
        "threadId": turn.thread,
        "runId": turn.run,
        "nodeId": node_id,
        "status": if done { "completed" } else { "active" },
        "kind": "todo_list",
        "steps": steps,
    }));
    let status = if done { "completed" } else { "running" };
    let mut item = base(
        turn,
        &item_id,
        &node_id,
        native,
        &native_id,
        status,
        Some("Todo list"),
        started,
        completed,
        now,
    );
    item.insert("type".to_owned(), json!("todo_list"));
    item.insert("planId".to_owned(), json!(plan));
    item.insert("steps".to_owned(), json!(steps));
    out.item(Value::Object(item));
}

/// The row that says the context was compacted. True when it was sent now.
pub(super) fn compaction(turn: &mut Turn, out: &mut Out) -> bool {
    let native_id = format!("{}:compaction", turn.id);
    if turn.ordinals.contains_key(&native_id) {
        return false;
    }
    let now = out.now;
    let driver = out.driver().clone();
    let item_id = derive::turn_item_from_provider_item(&driver, &native_id);
    let native = out.native_ref(&native_id, "weak");
    let root = turn.root_node.clone();
    let started = turn.started_at;
    let mut item = base(
        turn,
        &item_id,
        &root,
        native,
        &native_id,
        "completed",
        Some("Context compacted"),
        started,
        Some(now),
        now,
    );
    item.insert("type".to_owned(), json!("compaction"));
    item.insert("driver".to_owned(), json!(driver));
    out.item(Value::Object(item));
    // The step before the compaction would otherwise be the newest usage.
    turn.usage.last = None;
    true
}

/// A failure OpenCode reported, or one of the adapter's.
pub(super) fn failure(
    message: &str,
    class: FailureClass,
    code: Option<&str>,
    retryable: Option<bool>,
    reset_at: Option<&str>,
) -> ProviderFailure {
    provider_failure(FailureInput {
        message: Some(message),
        class: Some(class),
        code,
        retryable,
        reset_at,
        ..FailureInput::default()
    })
}

/// How a turn ended.
pub(super) struct Ending {
    /// `completed`, `interrupted`, `failed` or `cancelled`.
    pub status: &'static str,
    pub failure: Option<ProviderFailure>,
    /// The server or its events are gone: the native thread takes no more turns.
    pub broken: bool,
}

impl Ending {
    pub fn of(status: &'static str) -> Self {
        Self {
            status,
            failure: None,
            broken: false,
        }
    }

    pub fn failed(failure: ProviderFailure) -> Self {
        Self {
            status: "failed",
            failure: Some(failure),
            broken: false,
        }
    }
}

impl State {
    /// `finalizeTurn`: ends the turn of a thread, once.
    pub(super) fn finalize(
        &mut self,
        native: &str,
        out: &mut Out,
        mut ending: Ending,
        catalog: Option<CatalogModel>,
    ) {
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        let Some(mut turn) = thread.turn.take() else {
            return;
        };
        // Whoever waits to send the prompt is let go.
        if let Some(prior) = turn.prior_wake.take() {
            prior.send_replace(true);
        }
        if let Some(lost) = &self.lost {
            ending = Ending {
                status: "failed",
                failure: Some(lost.clone()),
                broken: true,
            };
        }
        let mut last_error = self.last_error();
        if ending.status == "completed"
            && let Some(overflow) = turn.context_overflow.take()
        {
            last_error = json!(overflow.message);
            ending = Ending::failed(overflow);
        }
        if ending.status == "failed"
            && let Some(failure) = &mut ending.failure
            && failure.class == FailureClass::UsageLimit
            && failure.reset_at.is_none()
        {
            failure.reset_at = turn
                .retry
                .as_ref()
                .and_then(|it| it.failure.reset_at.clone());
        }
        turn.held_text = None;
        let ids: Vec<String> = turn.parts.keys().cloned().collect();
        for id in ids {
            text_part(&mut turn, out, &id, true);
        }
        let provider_turn_id = turn.id.clone();
        let pending = self
            .requests
            .iter()
            .filter(|(_, pending)| pending.turn == provider_turn_id || pending.session == native);
        let pending: Vec<String> = pending.map(|(id, _)| id.clone()).collect();
        // Their records name the turn, which is out of its thread just now.
        for id in pending {
            self.resolve_request(&id, "cancelled", out, Some(&mut turn));
        }
        // OpenCode can keep a prompt it was given even after it took a Stop.
        let dropped = ending.status == "interrupted" && turn.unsent_prompt.is_some();
        let failure = ending.failure.clone().filter(|_| ending.status == "failed");
        retry(&mut turn, out, ending.status, failure.as_ref());
        let window = catalog.and_then(|it| it.window);
        provider_turn(&turn, out, ending.status, Some(out.now), dropped, window);
        let head = turn
            .native_user_message
            .as_ref()
            .map(|message| out.native_ref(message, "weak"));
        let broken = if ending.broken { "error" } else { "idle" };
        let mut patch = json!({"status": if turn.is_root { "active" } else { broken }});
        if let Some(head) = head {
            patch["nativeConversationHeadRef"] = head;
        }
        self.thread_changed(native, out, patch);
        if let Some(thread) = self.threads.get_mut(native) {
            thread.last_status = Some(ending.status);
        }
        // A subagent's turn is no run of talia's: its node says how it ended.
        if !turn.is_root {
            let session = out.native_ref(native, "strong");
            out.node(turn.root_turn(session, ending.status, Some(out.now)));
            return;
        }
        let working = self
            .threads
            .values()
            .any(|it| it.turn.as_ref().is_some_and(|turn| turn.is_root));
        let failed = ending.status == "failed";
        let status = if working {
            "running"
        } else if failed {
            "error"
        } else {
            "ready"
        };
        let error = if failed { last_error } else { Value::Null };
        self.session_status(status, Some(error), out);
        let terminal = match ending.status {
            "failed" => {
                let failure = ending.failure.unwrap_or_else(|| {
                    let message = self.session.last_error.as_ref();
                    provider_failure(FailureInput {
                        message: message.map(|it| it.as_str()),
                        class: Some(FailureClass::ProviderError),
                        ..FailureInput::default()
                    })
                });
                let key = failure_key(&turn);
                TerminalStatus::Failed(Box::new(TurnFailure {
                    failure,
                    #[allow(clippy::cast_possible_wrap)]
                    item_ordinal: turn.ordinal(&key) as i64,
                    item_id: None,
                    rate_limited: None,
                    model_cooldown: None,
                    retry: turn.retry.as_ref().map(|it| it.retry.clone()),
                    retry_started_at: turn.retry.as_ref().map(|it| it.started_at),
                    child_turns_continue: false,
                }))
            }
            "interrupted" => TerminalStatus::Interrupted { reason: None },
            "cancelled" => TerminalStatus::Cancelled { reason: None },
            _ => TerminalStatus::Completed { reason: None },
        };
        out.push(AdapterEvent::TurnTerminal {
            provider_thread: turn.asked_thread.clone(),
            turn: turn.id.clone(),
            run_ordinal: turn.run_ordinal,
            status: terminal,
            disposition: if ending.broken {
                Disposition::Broken
            } else {
                Disposition::Reusable
            },
            prompt_dropped: dropped,
            retained_requests: None,
        });
    }
}
