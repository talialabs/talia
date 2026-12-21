//! Questions about a line of the CLI. They read the raw JSON, as upstream
//! does: the CLI sends more than any type says.

use serde_json::Value;
use talia_claude_cli::{Body, Message};
use talia_prims::js;

use crate::failure;
use crate::items::Status;

pub(crate) fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `== null`.
pub(crate) fn is_null(value: &Value, key: &str) -> bool {
    value.get(key).is_none_or(Value::is_null)
}

pub(crate) fn is_true(value: &Value, key: &str) -> bool {
    value.get(key) == Some(&Value::Bool(true))
}

/// A `system` line of this subtype.
pub(crate) fn is_system(message: &Message, subtype: &str) -> bool {
    message.kind() == "system" && message.subtype() == Some(subtype)
}

/// A line of the turn's main agent.
pub(crate) fn is_root(message: &Message) -> bool {
    is_null(&message.raw, "parent_tool_use_id")
}

/// The content blocks of a message, or its text.
pub(crate) fn content(message: &Message) -> &Value {
    message
        .raw
        .get("message")
        .and_then(|inner| inner.get("content"))
        .unwrap_or(&Value::Null)
}

pub(crate) fn blocks(message: &Message) -> &[Value] {
    content(message).as_array().map_or(&[], Vec::as_slice)
}

/// The text blocks of a message, joined.
pub(crate) fn text_of(content: &Value) -> String {
    match content {
        Value::Array(parts) => parts
            .iter()
            .filter(|part| str_of(part, "type") == Some("text"))
            .filter_map(|part| str_of(part, "text"))
            .collect(),
        _ => String::new(),
    }
}

pub(crate) fn api_message<'a>(message: &'a Message, key: &str) -> Option<&'a Value> {
    message.raw.get("message").and_then(|inner| inner.get(key))
}

pub(crate) fn model(message: &Message) -> &str {
    api_message(message, "model")
        .and_then(Value::as_str)
        .unwrap_or("")
}

pub(crate) fn message_id(message: &Message) -> &str {
    api_message(message, "id")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// The model name of what the CLI writes itself.
pub(crate) const SYNTHETIC: &str = "<synthetic>";

/// The subagent call a line belongs to; only for whole messages.
pub(crate) fn parent_tool_use(message: &Message) -> Option<&str> {
    match message.kind() {
        "assistant" | "user" => message.parent_tool_use_id(),
        _ => None,
    }
}

/// The start of the root's turn: init, or a frame of the main agent.
pub(crate) fn is_root_turn_frame(message: &Message) -> bool {
    is_system(message, "init")
        || (matches!(message.kind(), "user" | "assistant" | "stream_event") && is_root(message))
}

/// Frames that wait until Claude acknowledged the prompt.
pub(crate) fn is_echo_gated(message: &Message) -> bool {
    match message.kind() {
        "assistant" | "stream_event" | "user" => {
            message.raw.get("parent_tool_use_id") == Some(&Value::Null)
        }
        "result" => true,
        _ => false,
    }
}

/// The tool calls a line is about.
pub(crate) fn frame_tool_uses(message: &Message) -> Vec<&str> {
    let own = (message.kind() == "system")
        .then(|| str_of(&message.raw, "tool_use_id"))
        .flatten();
    message
        .parent_tool_use_id()
        .into_iter()
        .chain(own)
        .collect()
}

/// The prompts a line answers.
pub(crate) fn echoed_prompts(message: &Message) -> Vec<&str> {
    match message.raw.get("user_message_uuids") {
        Some(Value::Array(uuids)) => uuids.iter().filter_map(Value::as_str).collect(),
        _ => str_of(&message.raw, "user_message_uuid")
            .into_iter()
            .collect(),
    }
}

/// The prompt and state of a `command_lifecycle` line.
pub(crate) fn prompt_lifecycle(message: &Message) -> Option<(&str, &str)> {
    match &message.body {
        Body::CommandLifecycle(lifecycle) => Some((&lifecycle.command_uuid, &lifecycle.state)),
        _ => None,
    }
}

pub(crate) fn is_task_notification_result(message: &Message) -> bool {
    message.kind() == "result"
        && message.raw.get("origin").and_then(|o| str_of(o, "kind")) == Some("task-notification")
}

pub(crate) fn num_turns(message: &Message) -> Option<f64> {
    message.raw.get("num_turns").and_then(Value::as_f64)
}

/// What a blocking Stop hook told Claude when it continued the turn.
pub(crate) fn stop_hook_feedback(message: &Message) -> Option<String> {
    if message.kind() != "user" || !is_root(message) || !is_true(&message.raw, "isSynthetic") {
        return None;
    }
    let text = match content(message) {
        Value::String(text) => text.clone(),
        blocks => text_of(blocks),
    };
    text.strip_prefix("Stop hook feedback:\n")
        .map(str::to_owned)
}

/// The mod whose terminal pane waits for the user.
pub(crate) fn focused_pane_plugin(message: &Message) -> Option<String> {
    if !is_system(message, "ui_panes") {
        return None;
    }
    let trimmed = |value: &Value, key: &str| {
        str_of(value, key)
            .map(js::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let pane_id = trimmed(&message.raw, "focus_requested_id")?;
    let plugin = message
        .raw
        .get("panes")
        .and_then(Value::as_array)
        .and_then(|panes| {
            panes
                .iter()
                .find(|pane| str_of(pane, "id") == Some(&pane_id))
        })
        .and_then(|pane| trimmed(pane, "plugin"));
    Some(plugin.unwrap_or(pane_id))
}

/// `claudeWritesUpdatesAsThinking`: from Claude 5.1 on, text before a tool
/// call arrives as a second thinking block.
pub(crate) fn writes_updates_as_thinking(model: &str) -> bool {
    failure::regex!(MODEL, r"claude-[a-z]+-(\d+)(?:-(\d+))?");
    MODEL.captures(model).is_some_and(|found| {
        let major: u32 = found[1].parse().unwrap_or(0);
        // A long second number is a date.
        let minor = found
            .get(2)
            .filter(|digits| digits.len() <= 2)
            .map_or(0, |digits| digits.as_str().parse().unwrap_or(0));
        major > 5 || (major == 5 && minor >= 1)
    })
}

/// `normalizeClaudeResultText`.
pub(crate) fn collapse_whitespace(text: &str) -> String {
    text.split(js::is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A `result` line.
#[derive(Clone, Copy)]
pub(crate) struct ResultFrame<'a>(pub &'a Value);

impl<'a> ResultFrame<'a> {
    pub fn of(message: &'a Message) -> Option<Self> {
        (message.kind() == "result").then_some(Self(&message.raw))
    }
    pub fn subtype(&self) -> &'a str {
        str_of(self.0, "subtype").unwrap_or("")
    }
    pub fn success(&self) -> bool {
        self.subtype() == "success"
    }
    pub fn is_error(&self) -> bool {
        is_true(self.0, "is_error")
    }
    pub fn text(&self) -> &'a str {
        str_of(self.0, "result").unwrap_or("")
    }
    pub fn errors(&self) -> Vec<&'a str> {
        self.0
            .get("errors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    }
    pub fn terminal_reason(&self) -> Option<&'a str> {
        str_of(self.0, "terminal_reason")
    }
    pub fn api_error_status(&self) -> Option<f64> {
        self.0.get("api_error_status").and_then(Value::as_f64)
    }
    pub fn local_command(&self) -> Option<&'a str> {
        str_of(self.0, "local_command")
    }
    pub fn aborted(&self) -> bool {
        matches!(
            self.terminal_reason(),
            Some("aborted_tools" | "aborted_streaming")
        )
    }
    /// `resultUserFacingError`.
    pub fn user_facing_error(&self) -> Option<String> {
        if self.success() && !self.is_error() {
            return None;
        }
        self.errors()
            .into_iter()
            .find(|error| !error.starts_with("[ede_diagnostic]"))
            .map(str::to_owned)
    }
    pub fn status(&self, hint: Option<&str>) -> Status {
        failure::terminal_status(self, hint)
    }
}
