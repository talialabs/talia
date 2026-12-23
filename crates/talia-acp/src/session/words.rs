//! What a subagent says and calls in a session of its own, shown in its thread
//! (`projectSubagentNotification`, `projectSubagentTool`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::{Value, json};
use talia_model::*;

use super::emit::Emit;
use super::text::later;
use super::turn::{shows, status_name};
use crate::chunks;
use crate::js::{Object, object, put};
use crate::model::{CallStatus, ToolCall, command_identity, mcp_identity, merge_tool_call};
use crate::update::{Speaker, Update};

/// Upstream's `ACP_SUBAGENT_TEXT_FLUSH_INTERVAL`.
const FLUSH: Duration = Duration::from_millis(400);

/// What a subagent's thread holds of its own work, by native id.
#[derive(Debug, Clone, Default)]
pub(crate) struct Own {
    /// Where each item stands, after the task (ordinal 100).
    ordinals: BTreeMap<String, i64>,
    messages: BTreeMap<String, String>,
    /// Messages with text that was not written yet.
    held: BTreeSet<String>,
    due: Option<Timestamp>,
    /// Its calls, each with when it started.
    tools: BTreeMap<String, (ToolCall, Timestamp)>,
    /// How many updates of each were not shown since one was.
    skipped: BTreeMap<String, usize>,
    /// The command lines of the terminals each shows.
    commands: BTreeMap<String, Vec<String>>,
    /// Whether it has said anything itself since it was last started.
    pub spoke: bool,
    /// The message it said last (`assistantText`).
    last: Option<String>,
}

impl Own {
    pub fn ordinal(&mut self, native: &str) -> i64 {
        let next = 101 + i64::try_from(self.ordinals.len()).unwrap_or(0);
        *self.ordinals.entry(native.to_owned()).or_insert(next)
    }

    pub fn due(&self) -> Option<Timestamp> {
        self.due
    }

    /// What it said last since it was last started: its result, where the
    /// agent gives none.
    pub fn last_words(&self) -> Option<String> {
        let text = self.messages.get(self.last.as_ref()?)?;
        (!text.is_empty()).then(|| text.clone())
    }

    /// Drops what was said, so that a message that comes under an id of
    /// before begins anew.
    pub fn forget_words(&mut self) {
        self.messages.clear();
        self.held.clear();
        self.restart();
    }

    /// A new start: what was said before is not its result.
    pub fn restart(&mut self) {
        self.spoke = false;
        self.last = None;
    }
}

/// The thread a subagent's items are written in.
pub(super) struct Place<'a> {
    pub task: &'a str,
    pub thread: &'a ThreadId,
    pub provider_thread: Option<&'a ProviderThreadId>,
}

impl Place<'_> {
    fn root(&self, emit: &Emit<'_>) -> NodeId {
        emit.names.node(&format!("{}:child-root", self.task))
    }
}

impl Own {
    /// Adds to a message, or puts a whole one in its place
    /// (`emitSubagentAssistant`).
    pub fn say(
        &mut self,
        emit: &mut Emit<'_>,
        place: &Place<'_>,
        message_id: Option<&str>,
        text: &str,
        whole: bool,
    ) {
        if text.is_empty() && !whole {
            return;
        }
        let native = format!("{}:message:{}", place.task, message_id.unwrap_or("result"));
        let known = self.messages.contains_key(&native);
        let message = self.messages.entry(native.clone()).or_default();
        if whole {
            message.clear();
        }
        message.push_str(text);
        self.last = Some(native.clone());
        // The first piece and a whole message go out at once, the rest of a
        // stream now and then.
        if known && !whole {
            self.held.insert(native);
            self.due.get_or_insert_with(|| later(emit.now, FLUSH));
        } else {
            self.held.remove(&native);
            self.write(emit, place, &native);
        }
    }

    /// Writes what has been held back.
    pub fn flush(&mut self, emit: &mut Emit<'_>, place: &Place<'_>) {
        self.due = None;
        for native in std::mem::take(&mut self.held) {
            self.write(emit, place, &native);
        }
    }

    fn write(&mut self, emit: &mut Emit<'_>, place: &Place<'_>, native: &str) {
        let ordinal = self.ordinal(native);
        let Some(text) = self.messages.get(native) else {
            return;
        };
        let id = emit.names.message(native);
        let root = place.root(emit);
        let now = emit.now;
        emit.message(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": id,
            "threadId": place.thread,
            "runId": null,
            "nodeId": root,
            "role": "assistant",
            "text": text,
            "attachments": [],
            "streaming": false,
            "createdAt": now,
            "updatedAt": now,
        }));
        emit.item(json!({
            "id": emit.names.item(native),
            "threadId": place.thread,
            "runId": null,
            "nodeId": root,
            "providerThreadId": place.provider_thread,
            "providerTurnId": null,
            "nativeItemRef": emit.names.native(native, "weak"),
            "parentItemId": null,
            "ordinal": ordinal,
            "status": "completed",
            "title": null,
            "startedAt": now,
            "completedAt": now,
            "updatedAt": now,
            "messageId": id,
            "text": text,
            "type": "assistant_message",
            "streaming": false,
        }));
    }

    /// Shows one report of a call, if it changed anything.
    fn call(&mut self, emit: &mut Emit<'_>, place: &Place<'_>, incoming: &ToolCall) {
        if let Some(call) = self.merge(place, incoming, emit.now) {
            let status = status_name(call.status);
            self.write_call(emit, place, &call, status);
        }
    }

    /// The call as it now is, and the status to show it with; `None` when
    /// nothing that is seen changed.
    fn merge(
        &mut self,
        place: &Place<'_>,
        incoming: &ToolCall,
        now: Timestamp,
    ) -> Option<ToolCall> {
        let native = format!("{}:tool:{}", place.task, incoming.id);
        let mut incoming = incoming.clone();
        incoming.id.clone_from(&native);
        let known = self.tools.get(&native);
        let started = known.map(|(_, started)| *started);
        let previous = known.map(|(call, _)| call);
        let merged = merge_tool_call(previous, &incoming);
        let skipped = self.skipped.entry(native.clone()).or_default();
        let shows = shows(skipped, previous, &merged, merged.status);
        let started = started.unwrap_or(now);
        self.tools.insert(native, (merged.clone(), started));
        shows.then_some(merged)
    }

    fn write_call(
        &mut self,
        emit: &mut Emit<'_>,
        place: &Place<'_>,
        call: &ToolCall,
        status: &'static str,
    ) {
        let ordinal = self.ordinal(&call.id);
        let now = emit.now;
        let started = self
            .tools
            .get(&call.id)
            .map_or(now, |(_, started)| *started);
        let over = matches!(status, "completed" | "failed" | "interrupted");
        let mut item = Object::new();
        let title = call.title.as_deref().or(call.kind.as_deref());
        let title = title.unwrap_or("Tool");
        item.insert("title".to_owned(), json!(title));
        let mut name = title.to_owned();
        let lines = self.commands.get(&call.id);
        let run = lines.and_then(|lines| lines.iter().find_map(|line| command_identity(line)));
        if let Some(identity) = mcp_identity(call).or(run) {
            let output = object(call.data.get("rawOutput"));
            let result = output.map(|it| object(it.get("result")).unwrap_or(it));
            let mut asked = Object::new();
            asked.insert("serverName".to_owned(), json!(identity.server));
            asked.insert("toolName".to_owned(), json!(identity.tool));
            let source = result.and_then(|it| object(it.get("_meta"))?.get("source"));
            put(&mut asked, "source", source.cloned());
            item.extend(crate::mcp::presentation(&asked));
            name = format!("{}.{}", identity.server, identity.tool);
        }
        let given = |key: &str| call.data.get(key).filter(|value| !value.is_null());
        let output = given("rawOutput").or_else(|| given("content"));
        for (key, value) in [
            ("id", json!(emit.names.item(&call.id))),
            ("threadId", json!(place.thread)),
            ("runId", Value::Null),
            ("nodeId", json!(place.root(emit))),
            ("providerThreadId", json!(place.provider_thread)),
            ("providerTurnId", Value::Null),
            (
                "nativeItemRef",
                json!(emit.names.native(&call.id, "strong")),
            ),
            ("parentItemId", Value::Null),
            ("ordinal", json!(ordinal)),
            ("status", json!(status)),
            ("startedAt", json!(started)),
            ("completedAt", json!(over.then_some(now))),
            ("updatedAt", json!(now)),
            ("type", json!("dynamic_tool")),
            ("toolName", json!(name)),
            ("input", given("rawInput").cloned().unwrap_or(Value::Null)),
            ("output", output.cloned().unwrap_or(Value::Null)),
        ] {
            item.insert(key.to_owned(), value);
        }
        emit.item(Value::Object(item));
    }

    /// Ends what was left running when the subagent is over
    /// (`terminalizeSubagentTools`).
    pub fn end_calls(&mut self, emit: &mut Emit<'_>, place: &Place<'_>) {
        let open: Vec<ToolCall> = self
            .tools
            .values()
            .filter(|(call, _)| {
                matches!(status_name(call.status), "running" | "pending" | "waiting")
            })
            .map(|(call, _)| call.clone())
            .collect();
        for mut call in open {
            call.status = Some(CallStatus::Failed);
            if let Some((known, _)) = self.tools.get_mut(&call.id) {
                known.clone_from(&call);
            }
            self.write_call(emit, place, &call, "interrupted");
        }
    }

    /// Writes the calls that are still open once more, as its turn is now
    /// another (`syncNativeChildren`).
    pub fn show_open_calls(&mut self, emit: &mut Emit<'_>, place: &Place<'_>) {
        let open: Vec<ToolCall> = self
            .tools
            .values()
            .filter(|(call, _)| matches!(status_name(call.status), "running" | "pending"))
            .map(|(call, _)| call.clone())
            .collect();
        for call in open {
            self.write_call(emit, place, &call, status_name(call.status));
        }
    }

    /// One update of the subagent's own session. `commands` are those of the
    /// terminals that the call shows.
    pub fn update(
        &mut self,
        emit: &mut Emit<'_>,
        place: &Place<'_>,
        update: Update,
        commands: Option<&Vec<String>>,
    ) {
        match update {
            Update::Text { message_id, text } => {
                self.spoke |= !text.is_empty();
                self.say(emit, place, message_id.as_deref(), &text, false);
            }
            Update::Message {
                speaker: Speaker::Agent,
                message_id,
                text,
            } => {
                self.spoke |= !text.is_empty();
                self.say(emit, place, Some(&message_id), &text, true);
            }
            Update::ToolCall(call) => {
                if let Some(commands) = commands {
                    let native = format!("{}:tool:{}", place.task, call.id);
                    self.commands.insert(native, commands.clone());
                }
                self.call(emit, place, &call);
            }
            Update::Content { id, content } if content["type"] == "content" => {
                let native = format!("{}:tool:{id}", place.task);
                let known = self.tools.get(&native).map(|(call, _)| call);
                if let Some(call) = chunks::appended(known, &id, &content) {
                    self.call(emit, place, &call);
                }
            }
            _ => {}
        }
    }
}
