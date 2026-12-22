//! What Claude writes of its agents into transcript files, and what of it shows
//! in their threads (`workflowAgentTranscript.ts`, `workflowAgentAnswers.ts`
//! and `projectSubagentTranscriptLine`).

use indexmap::IndexMap;
use serde_json::Value;
use talia_claude_cli::Message;
use talia_model::*;
use talia_prims::js;

use crate::api::TranscriptCursor;
use crate::frames::{self, str_of};
use crate::items::Status;
use crate::output::{Output, non_execution_kind, tool_results};
use crate::present::{mcp_presentation, tool_use_meta};
use crate::session::ClaudeEvents;
use crate::subagents::Said;
use crate::tools::{ToolCall, tool_uses};

/// How long Claude may take to write the last lines of an agent that ended.
pub(crate) const FLUSH_MS: i64 = 500;

/// How often the transcripts of running agents are read.
pub(crate) const POLL_MS: i64 = 1_000;

/// The lines that are a message of the conversation; the harness's own notes
/// and lines without an id, which could not be shown twice alike, are not.
fn lines(contents: &str) -> impl Iterator<Item = Value> {
    contents.split('\n').filter_map(|line| {
        let entry: Value = serde_json::from_str(line).ok()?;
        let kind = str_of(&entry, "type")?;
        let named = str_of(&entry, "uuid").is_some_and(|uuid| !js::trim(uuid).is_empty());
        let meta = entry.get("isMeta") == Some(&Value::Bool(true));
        (matches!(kind, "assistant" | "user") && named && !meta).then_some(entry)
    })
}

fn content(line: &Value) -> Option<&Value> {
    line.get("message")?.get("content")
}

/// `isClaudeTranscriptConversationLine`.
fn is_conversation(line: &Value) -> bool {
    str_of(line, "uuid").is_some()
        && matches!(
            (str_of(line, "type"), content(line)),
            (Some("assistant"), Some(Value::Array(_)))
                | (Some("user"), Some(Value::Array(_) | Value::String(_)))
        )
}

/// `isClaudeTranscriptTurnEnd`: the agent has nothing more to do.
pub(crate) fn ends_turn(line: &Value) -> bool {
    let reason = line.get("message").and_then(|it| str_of(it, "stop_reason"));
    str_of(line, "type") == Some("assistant") && reason.is_some_and(|reason| reason != "tool_use")
}

/// The closing reply so far: the text of the last message, unless other work
/// follows it (`claudeTranscriptReply`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Reply {
    message: Option<String>,
    pub text: String,
}

pub(crate) fn reply(before: Option<Reply>, line: &Value) -> Option<Reply> {
    if !is_conversation(line) {
        return before;
    }
    let text = content(line).map(frames::text_of).unwrap_or_default();
    if str_of(line, "type") != Some("assistant") || text.is_empty() {
        return None;
    }
    let message = line.get("message").and_then(|it| str_of(it, "id"));
    // Claude writes the blocks of one message as separate lines.
    let text = match &before {
        Some(before) if message.is_some() && before.message.as_deref() == message => {
            format!("{}\n{text}", before.text)
        }
        _ => text,
    };
    Some(Reply {
        message: message.map(str::to_owned),
        text,
    })
}

/// What an agent's replies say of how it runs (`WorkflowAgentMetadata`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Metadata {
    message: Option<String>,
    pub effort: Option<String>,
    pub speed: Option<String>,
}

fn trimmed(value: Option<&Value>) -> Option<String> {
    let text = js::trim(value?.as_str()?);
    (!text.is_empty()).then(|| text.to_owned())
}

pub(crate) fn metadata(known: &mut Metadata, line: &Value) {
    if str_of(line, "type") != Some("assistant")
        || line.get("isMeta") == Some(&Value::Bool(true))
        || line.get("isApiErrorMessage") == Some(&Value::Bool(true))
    {
        return;
    }
    let message = line.get("message");
    let id = trimmed(message.and_then(|it| it.get("id")));
    let effort = trimmed(line.get("effort"));
    let speed = trimmed(message.and_then(|it| it.get("usage")?.get("speed")));
    // A later block of the same reply adds to it; another reply starts over.
    if id.is_none() || id != known.message {
        *known = Metadata::default();
    }
    known.message = id.or_else(|| known.message.take());
    known.effort = effort.or_else(|| known.effort.take());
    known.speed = speed.or_else(|| known.speed.take());
}

/// The thread of an agent, as lines of its transcript are added to it.
pub(crate) struct Target<'a> {
    pub thread: &'a ThreadId,
    pub root: &'a NodeId,
    /// The ordinal of the thread's last item.
    pub ordinal: &'a mut u64,
    /// The calls that still wait for a result.
    pub calls: &'a mut IndexMap<String, ToolCall>,
    /// When the user asked to stop the agent.
    pub stopped_at: Option<Timestamp>,
}

impl Target<'_> {
    fn next(&mut self) -> u64 {
        *self.ordinal += 1;
        *self.ordinal
    }
}

impl ClaudeEvents {
    /// Reads what the file holds after `cursor`. `each` gets every line, and
    /// `None` where a replaced or shortened file is read again from the start.
    /// `None` if nothing could be read, else whether the end was reached.
    pub(crate) fn read_transcript(
        &mut self,
        folder: &str,
        agent: &str,
        cursor: &mut TranscriptCursor,
        mut each: impl FnMut(&mut Self, Option<Value>),
    ) -> Option<bool> {
        let lookup = std::sync::Arc::clone(&self.config.lookup);
        let cwd = self.config.session.cwd.to_string();
        let mut read_any = false;
        // Reads are capped, and a settled reply can lie beyond the cap.
        while let Some(read) = lookup.agent_transcript(Some(&cwd), folder, agent, *cursor) {
            read_any = true;
            if read.start < cursor.offset {
                each(self, None);
            }
            // A line longer than the cap cannot be passed; stop, do not spin.
            let advanced = read.cursor.offset != cursor.offset;
            *cursor = read.cursor;
            for line in lines(&read.contents) {
                each(self, Some(line));
            }
            if !read.truncated || !advanced {
                return Some(true);
            }
        }
        read_any.then_some(false)
    }

    /// `projectSubagentTranscriptLine`. Whether the line showed a reply.
    pub(crate) fn project_line(&mut self, target: &mut Target<'_>, line: &Value) -> bool {
        if !is_conversation(line) {
            return false;
        }
        let written = str_of(line, "timestamp").and_then(talia_prims::DateTimeUtc::parse);
        // What the line says happened when it was written.
        let now = self.now;
        self.now = written.map_or(now, Into::into);
        let message = Message::new(line.clone());
        for (id, name, input) in tool_uses(&message) {
            if !target.calls.contains_key(id) {
                let meta = tool_use_meta(&message.raw, id);
                let presentation = Some(mcp_presentation(Some(name), meta));
                self.start_in(target, id, name, input.clone(), presentation);
            }
        }
        for result in tool_results(&message) {
            let id = result.tool_use_id;
            let call = match target.calls.get(id) {
                Some(call) => call.clone(),
                None => {
                    let empty = serde_json::json!({});
                    self.start_in(target, id, result.tool_name(), empty, None)
                }
            };
            let kind = non_execution_kind(&message.raw, id);
            // A denial written before Stop, a declined approval, is not Stop's.
            let stopped = target.stopped_at.is_some_and(|at| self.now >= at)
                && message.raw.get("toolDenialKind").is_some();
            let status = match kind.as_deref() {
                Some("cancelled") => Status::Cancelled,
                Some("interrupted") => Status::Interrupted,
                _ if !result.is_error() => Status::Completed,
                _ if stopped => Status::Interrupted,
                _ => Status::Failed,
            };
            let mut output = result.output.clone();
            if call.name.starts_with("mcp__") {
                output = output.without_forged_app();
            }
            self.emit_tool_call(None, &call, &output, status, kind);
            target.calls.shift_remove(id);
        }
        let replied = str_of(line, "type") == Some("assistant") && self.say_line(target, &message);
        self.now = now;
        replied
    }

    fn start_in(
        &mut self,
        target: &mut Target<'_>,
        id: &str,
        name: &str,
        input: Value,
        presentation: Option<crate::present::Presentation>,
    ) -> ToolCall {
        let call = ToolCall {
            id: id.to_owned(),
            name: name.to_owned(),
            input,
            thread_id: target.thread.clone(),
            root_node: target.root.clone(),
            root: false,
            ordinal: target.next(),
            started_at: self.now,
            presentation,
            streamed: false,
            backgrounded: false,
        };
        target.calls.insert(call.id.clone(), call.clone());
        self.emit_tool_call(None, &call, &Output::None, Status::Running, None);
        call
    }

    /// The thinking and the text of a reply.
    fn say_line(&mut self, target: &mut Target<'_>, message: &Message) -> bool {
        let uuid = message.uuid().unwrap_or("").to_owned();
        let ordinals: Vec<(String, String)> = frames::blocks(message)
            .iter()
            .filter(|block| str_of(block, "type") == Some("thinking"))
            .filter_map(|block| str_of(block, "thinking"))
            .filter(|text| !js::trim(text).is_empty())
            .enumerate()
            .map(|(index, text)| (format!("{uuid}:thinking:{index}"), text.to_owned()))
            .collect();
        for (native_item, text) in ordinals {
            let ordinal = target.next();
            self.think(target.thread, target.root, &native_item, ordinal, text);
        }
        let text = frames::text_of(frames::content(message));
        if text.is_empty() {
            return false;
        }
        let said = Said {
            native_item: &uuid,
            prompt: false,
            sender: None,
            workflow_script: None,
            text: &text,
            ordinal: target.next(),
        };
        self.say(target.thread, target.root, said);
        true
    }

    /// The calls that never got a result.
    pub(crate) fn end_calls_of(&mut self, calls: &mut IndexMap<String, ToolCall>) {
        for (_, call) in std::mem::take(calls) {
            self.emit_tool_call(None, &call, &Output::None, Status::Interrupted, None);
        }
    }
}
