//! What the CLI writes, apart from the control protocol, and the user prompts
//! written to it.
//!
//! The CLI changes faster than talia, so a [`Message`] always keeps the parsed
//! line as it arrived in [`Message::raw`]. [`Message::body`] is a typed view of
//! the fields talia knows; a kind it does not know, or a known kind of an
//! unexpected shape, is [`Body::Unknown`] and nothing is rejected.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// One line of the CLI's stdout that the caller is meant to see.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub raw: Value,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Assistant(Assistant),
    User(User),
    Result(Box<ResultMessage>),
    System(System),
    StreamEvent(StreamEvent),
    RateLimit(RateLimit),
    CommandLifecycle(CommandLifecycle),
    ToolProgress(ToolProgress),
    ToolUseSummary(ToolUseSummary),
    PromptSuggestion(PromptSuggestion),
    AuthStatus(AuthStatus),
    ConversationReset(ConversationReset),
    Unknown,
}

fn view<T: serde::de::DeserializeOwned>(raw: &Value) -> Option<T> {
    T::deserialize(raw).ok()
}

impl Message {
    pub fn new(raw: Value) -> Self {
        let body = match raw.get("type").and_then(Value::as_str) {
            Some("assistant") => view(&raw).map(Body::Assistant),
            Some("user") => view(&raw).map(Body::User),
            Some("result") => view(&raw).map(|r| Body::Result(Box::new(r))),
            Some("system") => view::<SystemEnvelope>(&raw)
                .map(|envelope| Body::System(System::new(&raw, envelope))),
            Some("stream_event") => view(&raw).map(Body::StreamEvent),
            Some("rate_limit_event") => view(&raw).map(Body::RateLimit),
            Some("command_lifecycle") => view(&raw).map(Body::CommandLifecycle),
            Some("tool_progress") => view(&raw).map(Body::ToolProgress),
            Some("tool_use_summary") => view(&raw).map(Body::ToolUseSummary),
            Some("prompt_suggestion") => view(&raw).map(Body::PromptSuggestion),
            Some("auth_status") => view(&raw).map(Body::AuthStatus),
            Some("conversation_reset") => view(&raw).map(Body::ConversationReset),
            _ => None,
        };
        Self {
            raw,
            body: body.unwrap_or(Body::Unknown),
        }
    }

    /// The `type` field.
    pub fn kind(&self) -> &str {
        self.raw.get("type").and_then(Value::as_str).unwrap_or("")
    }

    /// The `subtype` field, for `system` and `result` lines.
    pub fn subtype(&self) -> Option<&str> {
        self.raw.get("subtype").and_then(Value::as_str)
    }

    pub fn session_id(&self) -> Option<&str> {
        self.raw.get("session_id").and_then(Value::as_str)
    }

    pub fn uuid(&self) -> Option<&str> {
        self.raw.get("uuid").and_then(Value::as_str)
    }

    /// The tool call of the `Agent` that a subagent's line belongs to.
    pub fn parent_tool_use_id(&self) -> Option<&str> {
        self.raw.get("parent_tool_use_id").and_then(Value::as_str)
    }
}

/// A model reply holding one finished content block.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Assistant {
    pub message: ApiMessage,
    pub parent_tool_use_id: Option<String>,
    pub session_id: Option<String>,
    pub uuid: Option<String>,
    pub request_id: Option<String>,
    pub timestamp: Option<String>,
    /// Set on the reply of a failed request.
    pub error: Option<String>,
    /// Set when an interrupt cut the block.
    #[serde(default)]
    pub aborted: bool,
    pub user_message_uuid: Option<String>,
    #[serde(default)]
    pub user_message_uuids: Vec<String>,
    pub agent_id: Option<String>,
    pub subagent_type: Option<String>,
    pub task_description: Option<String>,
}

/// A Messages API message.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ApiMessage {
    pub id: Option<String>,
    pub role: Option<String>,
    pub model: Option<String>,
    pub content: Content,
    pub stop_reason: Option<String>,
    pub usage: Option<Value>,
}

/// Message content: plain text, or blocks.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Text(String),
    Blocks(Vec<ContentBlock>),
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::String(text) => Ok(Self::Text(text)),
            Value::Array(items) => Ok(Self::Blocks(
                items.into_iter().map(ContentBlock::from_value).collect(),
            )),
            _ => Err(serde::de::Error::custom("content is not text or blocks")),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Thinking {
        thinking: String,
    },
    RedactedThinking,
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: Option<Value>,
        is_error: bool,
    },
    /// Any other block, as it arrived: images, documents, server tools, MCP.
    Other(Value),
}

impl ContentBlock {
    pub fn from_value(value: Value) -> Self {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        let block = match value.get("type").and_then(Value::as_str) {
            Some("text") => text("text").map(|text| Self::Text { text }),
            Some("thinking") => text("thinking").map(|thinking| Self::Thinking { thinking }),
            Some("redacted_thinking") => Some(Self::RedactedThinking),
            Some("tool_use") => text("id")
                .zip(text("name"))
                .map(|(id, name)| Self::ToolUse {
                    id,
                    name,
                    input: value.get("input").cloned().unwrap_or(Value::Null),
                }),
            Some("tool_result") => text("tool_use_id").map(|tool_use_id| Self::ToolResult {
                tool_use_id,
                content: value.get("content").cloned(),
                is_error: value.get("is_error").and_then(Value::as_bool) == Some(true),
            }),
            _ => None,
        };
        block.unwrap_or(Self::Other(value))
    }
}

/// Everything the model receives that the client did not type: tool results,
/// replayed command output, compaction summaries, subagent prompts.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct User {
    pub message: ApiMessage,
    pub parent_tool_use_id: Option<String>,
    pub session_id: Option<String>,
    pub uuid: Option<String>,
    pub timestamp: Option<String>,
    #[serde(default, rename = "isSynthetic")]
    pub is_synthetic: bool,
    #[serde(default, rename = "isReplay")]
    pub is_replay: bool,
    pub tool_use_result: Option<Value>,
    #[serde(default)]
    pub tool_result_meta: Vec<Value>,
    pub origin: Option<Value>,
    pub agent_id: Option<String>,
    pub subagent_type: Option<String>,
    pub task_description: Option<String>,
}

/// The end of a turn.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ResultMessage {
    /// `success`, `error_during_execution`, `error_max_turns`, …
    pub subtype: String,
    #[serde(default)]
    pub is_error: bool,
    pub session_id: Option<String>,
    pub uuid: Option<String>,
    pub result: Option<String>,
    #[serde(default)]
    pub errors: Vec<String>,
    pub stop_reason: Option<String>,
    pub terminal_reason: Option<String>,
    pub num_turns: Option<u64>,
    pub duration_ms: Option<f64>,
    pub duration_api_ms: Option<f64>,
    pub total_cost_usd: Option<f64>,
    pub usage: Option<Value>,
    #[serde(rename = "modelUsage")]
    pub model_usage: Option<Value>,
    #[serde(default)]
    pub permission_denials: Vec<Value>,
    pub api_error_status: Option<f64>,
    pub startup_failure_reason: Option<String>,
    pub structured_output: Option<Value>,
    pub origin: Option<MessageOrigin>,
    pub local_command: Option<String>,
    pub user_message_uuid: Option<String>,
    #[serde(default)]
    pub user_message_uuids: Vec<String>,
    pub queued_turn_count: Option<u64>,
    pub result_index: Option<u64>,
}

/// Where a turn the CLI started by itself came from.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MessageOrigin {
    pub kind: String,
    #[serde(rename = "runId")]
    pub run_id: Option<String>,
}

/// An event of the Messages API stream, present with partial messages on.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct StreamEvent {
    pub event: Value,
    pub parent_tool_use_id: Option<String>,
    pub session_id: Option<String>,
    pub uuid: Option<String>,
    pub ttft_ms: Option<f64>,
    pub user_message_uuid: Option<String>,
    #[serde(default)]
    pub user_message_uuids: Vec<String>,
}

impl StreamEvent {
    /// `message_start`, `content_block_delta`, …
    pub fn event_type(&self) -> Option<&str> {
        self.event.get("type").and_then(Value::as_str)
    }

    /// The text a `content_block_delta` adds, by delta type: `text_delta`,
    /// `thinking_delta` or `input_json_delta`.
    pub fn delta(&self) -> Option<(&str, &str)> {
        let delta = self.event.get("delta")?;
        let kind = delta.get("type").and_then(Value::as_str)?;
        let field = match kind {
            "text_delta" => "text",
            "thinking_delta" => "thinking",
            "input_json_delta" => "partial_json",
            "signature_delta" => "signature",
            _ => return None,
        };
        Some((kind, delta.get(field)?.as_str()?))
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RateLimit {
    pub rate_limit_info: RateLimitInfo,
    pub session_id: Option<String>,
    pub uuid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RateLimitInfo {
    /// `allowed`, `allowed_warning` or `rejected`.
    pub status: String,
    #[serde(rename = "resetsAt")]
    pub resets_at: Option<f64>,
    #[serde(rename = "rateLimitType")]
    pub rate_limit_type: Option<String>,
    pub utilization: Option<f64>,
    #[serde(rename = "overageStatus")]
    pub overage_status: Option<String>,
    #[serde(rename = "isUsingOverage")]
    pub is_using_overage: Option<bool>,
    #[serde(rename = "errorCode")]
    pub error_code: Option<String>,
}

/// The CLI's progress on a prompt that had a uuid.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CommandLifecycle {
    pub command_uuid: String,
    /// `queued`, `started`, `completed` or `cancelled`.
    pub state: String,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ToolProgress {
    pub tool_use_id: String,
    pub tool_name: String,
    pub parent_tool_use_id: Option<String>,
    pub elapsed_time_seconds: Option<f64>,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ToolUseSummary {
    pub summary: String,
    #[serde(default)]
    pub preceding_tool_use_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PromptSuggestion {
    pub suggestion: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AuthStatus {
    #[serde(rename = "isAuthenticating")]
    pub is_authenticating: bool,
    #[serde(default)]
    pub output: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ConversationReset {
    pub new_conversation_id: String,
    pub trigger: Option<String>,
}

#[derive(Deserialize)]
struct SystemEnvelope {
    subtype: String,
    session_id: Option<String>,
    uuid: Option<String>,
}

/// A `system` line.
#[derive(Debug, Clone, PartialEq)]
pub struct System {
    pub subtype: String,
    pub session_id: Option<String>,
    pub uuid: Option<String>,
    pub kind: SystemKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SystemKind {
    Init(Box<Init>),
    Status(Status),
    CompactBoundary(CompactBoundary),
    ApiRetry(ApiRetry),
    ThinkingTokens(ThinkingTokens),
    TaskStarted(Box<TaskStarted>),
    TaskProgress(TaskProgress),
    TaskUpdated(TaskUpdated),
    TaskNotification(TaskNotification),
    BackgroundTasksChanged(BackgroundTasksChanged),
    HookStarted(Hook),
    HookProgress(Hook),
    HookResponse(Hook),
    SessionStateChanged(SessionStateChanged),
    SessionTitleChanged(SessionTitleChanged),
    CommandsChanged(CommandsChanged),
    LocalCommandOutput(LocalCommandOutput),
    PermissionDenied(PermissionDenied),
    Notification(Notification),
    Informational(Informational),
    /// Any other subtype; read [`Message::raw`].
    Other,
}

impl System {
    fn new(raw: &Value, envelope: SystemEnvelope) -> Self {
        let kind = match envelope.subtype.as_str() {
            "init" => view(raw).map(|v| SystemKind::Init(Box::new(v))),
            "status" => view(raw).map(SystemKind::Status),
            "compact_boundary" => view(raw).map(SystemKind::CompactBoundary),
            "api_retry" => view(raw).map(SystemKind::ApiRetry),
            "thinking_tokens" => view(raw).map(SystemKind::ThinkingTokens),
            "task_started" => view(raw).map(|v| SystemKind::TaskStarted(Box::new(v))),
            "task_progress" => view(raw).map(SystemKind::TaskProgress),
            "task_updated" => view(raw).map(SystemKind::TaskUpdated),
            "task_notification" => view(raw).map(SystemKind::TaskNotification),
            "background_tasks_changed" => view(raw).map(SystemKind::BackgroundTasksChanged),
            "hook_started" => view(raw).map(SystemKind::HookStarted),
            "hook_progress" => view(raw).map(SystemKind::HookProgress),
            "hook_response" => view(raw).map(SystemKind::HookResponse),
            "session_state_changed" => view(raw).map(SystemKind::SessionStateChanged),
            "session_title_changed" => view(raw).map(SystemKind::SessionTitleChanged),
            "commands_changed" => view(raw).map(SystemKind::CommandsChanged),
            "local_command_output" => view(raw).map(SystemKind::LocalCommandOutput),
            "permission_denied" => view(raw).map(SystemKind::PermissionDenied),
            "notification" => view(raw).map(SystemKind::Notification),
            "informational" => view(raw).map(SystemKind::Informational),
            _ => None,
        };
        Self {
            subtype: envelope.subtype,
            session_id: envelope.session_id,
            uuid: envelope.uuid,
            kind: kind.unwrap_or(SystemKind::Other),
        }
    }
}

/// The start of a turn.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Init {
    pub cwd: Option<String>,
    pub model: Option<String>,
    #[serde(rename = "permissionMode")]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerState>,
    #[serde(default)]
    pub slash_commands: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(rename = "apiKeySource")]
    pub api_key_source: Option<String>,
    pub claude_code_version: Option<String>,
    pub output_style: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct McpServerState {
    pub name: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Status {
    /// `requesting`, `compacting` or nothing.
    pub status: Option<String>,
    #[serde(rename = "permissionMode")]
    pub permission_mode: Option<String>,
    pub compact_result: Option<String>,
    pub compact_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CompactBoundary {
    pub compact_metadata: CompactMetadata,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CompactMetadata {
    pub trigger: Option<String>,
    pub pre_tokens: Option<u64>,
    pub post_tokens: Option<u64>,
    pub duration_ms: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ApiRetry {
    pub attempt: u64,
    pub max_retries: u64,
    pub retry_delay_ms: f64,
    pub error_status: Option<f64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ThinkingTokens {
    pub estimated_tokens: u64,
    pub estimated_tokens_delta: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TaskStarted {
    pub task_id: String,
    pub run_id: Option<String>,
    pub tool_use_id: Option<String>,
    pub description: Option<String>,
    pub task_type: Option<String>,
    pub subagent_type: Option<String>,
    pub prompt: Option<String>,
    pub spawn_depth: Option<u64>,
    pub parent_task_id: Option<String>,
    pub workflow_name: Option<String>,
    #[serde(default)]
    pub is_backgrounded: bool,
    #[serde(default)]
    pub skip_transcript: bool,
    #[serde(default)]
    pub ambient: bool,
    #[serde(default)]
    pub owned_by_subagent: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TaskUsage {
    pub total_tokens: Option<u64>,
    pub tool_uses: Option<u64>,
    pub duration_ms: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TaskProgress {
    pub task_id: String,
    pub run_id: Option<String>,
    pub tool_use_id: Option<String>,
    pub description: Option<String>,
    pub subagent_type: Option<String>,
    pub usage: Option<TaskUsage>,
    pub last_tool_name: Option<String>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TaskUpdated {
    pub task_id: String,
    pub run_id: Option<String>,
    pub patch: TaskPatch,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TaskPatch {
    pub status: Option<String>,
    pub description: Option<String>,
    pub end_time: Option<f64>,
    pub error: Option<String>,
    pub is_backgrounded: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TaskNotification {
    pub task_id: String,
    pub run_id: Option<String>,
    pub tool_use_id: Option<String>,
    /// `completed`, `failed` or `stopped`.
    pub status: String,
    pub output_file: Option<String>,
    pub summary: Option<String>,
    pub usage: Option<TaskUsage>,
    pub duration_ms: Option<f64>,
    #[serde(default)]
    pub summary_is_report: bool,
    #[serde(default)]
    pub skip_transcript: bool,
    #[serde(default)]
    pub ambient: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BackgroundTasksChanged {
    pub tasks: Vec<BackgroundTask>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BackgroundTask {
    pub task_id: String,
    pub run_id: Option<String>,
    pub task_type: Option<String>,
    pub subagent_type: Option<String>,
    pub description: Option<String>,
    pub parent_task_id: Option<String>,
    pub start_time: Option<f64>,
    #[serde(default)]
    pub ambient: bool,
}

/// A command hook from the user's settings.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Hook {
    pub hook_id: String,
    pub hook_name: Option<String>,
    pub hook_event: Option<String>,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub output: Option<String>,
    pub exit_code: Option<i64>,
    pub outcome: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SessionStateChanged {
    /// `idle`, `running` or `requires_action`.
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SessionTitleChanged {
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CommandsChanged {
    pub commands: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LocalCommandOutput {
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PermissionDenied {
    pub tool_name: String,
    pub tool_use_id: String,
    pub agent_id: Option<String>,
    pub decision_reason_type: Option<String>,
    pub decision_reason: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Notification {
    pub key: String,
    pub text: String,
    pub priority: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Informational {
    pub content: String,
    pub level: Option<String>,
    pub tool_use_id: Option<String>,
    #[serde(default)]
    pub prevent_continuation: bool,
}

/// How urgently a prompt sent during a turn is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Now,
    Next,
    Later,
}

/// A prompt, as one `user` line on the CLI's stdin.
#[derive(Debug, Clone, PartialEq)]
pub struct UserMessage {
    value: Value,
}

impl UserMessage {
    /// A prompt whose content is a plain string.
    pub fn text(text: impl Into<String>) -> Self {
        Self::content(Value::String(text.into()))
    }

    /// A prompt whose content is a list of Messages API content blocks.
    pub fn blocks(blocks: Vec<Value>) -> Self {
        Self::content(Value::Array(blocks))
    }

    fn content(content: Value) -> Self {
        let mut message = Map::new();
        message.insert("role".into(), "user".into());
        message.insert("content".into(), content);
        let mut value = Map::new();
        value.insert("type".into(), "user".into());
        value.insert("message".into(), Value::Object(message));
        value.insert("parent_tool_use_id".into(), Value::Null);
        Self {
            value: Value::Object(value),
        }
    }

    /// A line built by the caller, written as it is.
    pub fn from_value(value: Value) -> Self {
        Self { value }
    }

    /// Upstream sets the priority before the uuid; call them in that order.
    #[must_use]
    pub fn priority(mut self, priority: Priority) -> Self {
        let name = match priority {
            Priority::Now => "now",
            Priority::Next => "next",
            Priority::Later => "later",
        };
        self.set("priority", name.into());
        self
    }

    #[must_use]
    pub fn uuid(mut self, uuid: impl Into<String>) -> Self {
        self.set("uuid", uuid.into().into());
        self
    }

    fn set(&mut self, key: &str, value: Value) {
        if let Value::Object(map) = &mut self.value {
            map.insert(key.into(), value);
        }
    }

    pub fn as_value(&self) -> &Value {
        &self.value
    }
}

/// A text content block.
pub fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

/// An image content block from base64 data.
pub fn image_block(media_type: &str, base64: &str) -> Value {
    json!({"type": "image", "source": {"type": "base64", "media_type": media_type, "data": base64}})
}

/// A PDF document content block from base64 data.
pub fn pdf_block(base64: &str) -> Value {
    json!({"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": base64}})
}
