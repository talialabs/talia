//! What the CLI asks of the client, and the traits that answer.
//!
//! A handler's `cancel` token fires when the CLI withdraws the request or the
//! query closes. An answer returned after that is still written, as the SDK
//! writes it, unless the query closed.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

/// A handler failed; the text is sent to the CLI as the request's error.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct HandlerError(pub String);

/// Decides whether a tool may run: the SDK's `canUseTool`.
#[async_trait]
pub trait CanUseTool: Send + Sync {
    /// `None` sends no response at all.
    async fn can_use_tool(
        &self,
        request: ToolPermissionRequest,
        cancel: CancellationToken,
    ) -> Result<Option<PermissionResult>, HandlerError>;
}

#[async_trait]
pub trait HookCallback: Send + Sync {
    /// The hook's output object, `{}` for nothing; `None` leaves the response
    /// without one.
    async fn call(
        &self,
        input: HookInput,
        tool_use_id: Option<String>,
        cancel: CancellationToken,
    ) -> Result<Option<Value>, HandlerError>;
}

/// Answers an MCP server's request for input.
#[async_trait]
pub trait ElicitationHandler: Send + Sync {
    /// `None` sends no response: the request was answered elsewhere.
    async fn elicit(
        &self,
        request: ElicitationRequest,
        request_id: String,
        cancel: CancellationToken,
    ) -> Result<Option<ElicitationResult>, HandlerError>;
}

/// Shows a dialog of a kind named in `supported_dialog_kinds`.
#[async_trait]
pub trait UserDialogHandler: Send + Sync {
    /// `None` sends no response.
    async fn show(
        &self,
        request: UserDialogRequest,
        request_id: String,
        cancel: CancellationToken,
    ) -> Result<Option<UserDialogResult>, HandlerError>;
}

/// An MCP server living in this process. Messages are JSON-RPC 2.0.
#[async_trait]
pub trait SdkMcpServer: Send + Sync {
    /// The reply to a request (a message with a method and an id); ignored for
    /// notifications, which may return `Value::Null`.
    async fn handle(&self, message: Value) -> Result<Value, HandlerError>;
}

/// Receives the CLI's stderr as it arrives.
pub trait StderrHandler: Send + Sync {
    fn stderr(&self, chunk: &str);
}

impl<F: Fn(&str) + Send + Sync> StderrHandler for F {
    fn stderr(&self, chunk: &str) {
        self(chunk);
    }
}

/// A `can_use_tool` request.
#[derive(Debug, Clone, Deserialize)]
pub struct ToolPermissionRequest {
    pub tool_name: String,
    #[serde(default)]
    pub input: Value,
    /// Rules the CLI suggests for "always allow".
    #[serde(rename = "permission_suggestions")]
    pub suggestions: Option<Vec<PermissionUpdate>>,
    pub tool_use_id: String,
    pub agent_id: Option<String>,
    pub blocked_path: Option<String>,
    pub mcp_server: Option<McpProvenance>,
    pub decision_reason: Option<String>,
    pub decision_reason_type: Option<String>,
    pub title: Option<String>,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub default_to_no: Option<bool>,
    pub suppress_always_allow_rule: Option<bool>,
    pub requires_user_interaction: Option<bool>,
    pub matched_ask_rule: Option<MatchedAskRule>,
    /// The control request's id.
    #[serde(skip)]
    pub request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct McpProvenance {
    pub name: String,
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MatchedAskRule {
    pub source: Option<String>,
    pub tool_name: Option<String>,
    pub rule_content: Option<String>,
}

/// A change to the permission rules, kept as the CLI wrote it.
#[derive(Debug, Clone, PartialEq, Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct PermissionUpdate(pub Value);

impl PermissionUpdate {
    /// `addRules`, `setMode`, `addDirectories`, …
    pub fn kind(&self) -> Option<&str> {
        self.0.get("type").and_then(Value::as_str)
    }

    /// `session`, `localSettings`, …
    pub fn destination(&self) -> Option<&str> {
        self.0.get("destination").and_then(Value::as_str)
    }

    /// The same update applied elsewhere, keys in place.
    #[must_use]
    pub fn with_destination(mut self, destination: &str) -> Self {
        if let Value::Object(map) = &mut self.0 {
            map.insert("destination".into(), destination.into());
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionClassification {
    UserTemporary,
    UserPermanent,
    UserReject,
}

impl DecisionClassification {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserTemporary => "user_temporary",
            Self::UserPermanent => "user_permanent",
            Self::UserReject => "user_reject",
        }
    }
}

/// The answer to a [`ToolPermissionRequest`]. The client adds the request's
/// `toolUseID`, as the SDK does.
#[derive(Debug, Clone, PartialEq)]
pub enum PermissionResult {
    Allow {
        /// The input the tool runs with.
        updated_input: Option<Value>,
        updated_permissions: Option<Vec<PermissionUpdate>>,
        classification: Option<DecisionClassification>,
    },
    Deny {
        message: String,
        /// Stops the turn as well.
        interrupt: bool,
        classification: Option<DecisionClassification>,
    },
}

impl PermissionResult {
    /// The response body, keys in the order upstream writes them.
    pub(crate) fn into_value(self, tool_use_id: &str) -> Value {
        let mut body = Map::new();
        let id = |body: &mut Map<String, Value>| {
            body.insert("toolUseID".into(), tool_use_id.into());
        };
        match self {
            Self::Allow {
                updated_input,
                updated_permissions,
                classification,
            } => {
                body.insert("behavior".into(), "allow".into());
                if let Some(input) = updated_input {
                    body.insert("updatedInput".into(), input);
                }
                id(&mut body);
                if let Some(classification) = classification {
                    body.insert(
                        "decisionClassification".into(),
                        classification.as_str().into(),
                    );
                }
                if let Some(updates) = updated_permissions {
                    body.insert(
                        "updatedPermissions".into(),
                        Value::Array(updates.into_iter().map(|u| u.0).collect()),
                    );
                }
            }
            Self::Deny {
                message,
                interrupt,
                classification,
            } => {
                body.insert("behavior".into(), "deny".into());
                body.insert("message".into(), message.into());
                id(&mut body);
                if let Some(classification) = classification {
                    body.insert(
                        "decisionClassification".into(),
                        classification.as_str().into(),
                    );
                }
                if interrupt {
                    body.insert("interrupt".into(), true.into());
                }
            }
        }
        Value::Object(body)
    }
}

/// The input of a hook, kept whole with the fields every hook has.
#[derive(Debug, Clone, PartialEq)]
pub struct HookInput {
    pub raw: Value,
}

impl HookInput {
    fn text(&self, key: &str) -> Option<&str> {
        self.raw.get(key).and_then(Value::as_str)
    }

    pub fn event(&self) -> &str {
        self.text("hook_event_name").unwrap_or("")
    }

    pub fn session_id(&self) -> Option<&str> {
        self.text("session_id")
    }

    pub fn transcript_path(&self) -> Option<&str> {
        self.text("transcript_path")
    }

    pub fn cwd(&self) -> Option<&str> {
        self.text("cwd")
    }

    pub fn agent_id(&self) -> Option<&str> {
        self.text("agent_id")
    }

    pub fn agent_type(&self) -> Option<&str> {
        self.text("agent_type")
    }

    /// A `Stop` hook's scheduled wake-ups.
    pub fn session_crons(&self) -> Option<&Vec<Value>> {
        self.raw.get("session_crons").and_then(Value::as_array)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ElicitationRequest {
    #[serde(rename = "mcp_server_name")]
    pub server_name: String,
    pub message: String,
    /// `form` or `url`.
    pub mode: Option<String>,
    pub url: Option<String>,
    pub elicitation_id: Option<String>,
    pub requested_schema: Option<Value>,
    pub title: Option<String>,
    pub display_name: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElicitationAction {
    Accept,
    Decline,
    Cancel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ElicitationResult {
    pub action: ElicitationAction,
    pub content: Option<Value>,
}

impl ElicitationResult {
    pub(crate) fn into_value(self) -> Value {
        let mut body = Map::new();
        let action = match self.action {
            ElicitationAction::Accept => "accept",
            ElicitationAction::Decline => "decline",
            ElicitationAction::Cancel => "cancel",
        };
        body.insert("action".into(), action.into());
        if let Some(content) = self.content {
            body.insert("content".into(), content);
        }
        Value::Object(body)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct UserDialogRequest {
    pub dialog_kind: String,
    #[serde(default)]
    pub payload: Value,
    pub tool_use_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UserDialogResult {
    Completed(Value),
    Cancelled,
}

impl UserDialogResult {
    pub(crate) fn into_value(self) -> Value {
        match self {
            Self::Completed(result) => {
                serde_json::json!({"behavior": "completed", "result": result})
            }
            Self::Cancelled => serde_json::json!({"behavior": "cancelled"}),
        }
    }
}
