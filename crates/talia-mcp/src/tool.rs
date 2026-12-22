//! How a feature adds a tool.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Map, Value, json};
use talia_app::Registry;

use crate::caller::Caller;
use crate::catalogue::DEFINITIONS;
use crate::exposure::{TOOL_CALL, TOOL_SEARCH};

/// One call of a tool.
#[derive(Clone, Debug)]
pub struct ToolCall {
    pub caller: Arc<Caller>,
    /// They fit the tool's input schema: the required ones are there and
    /// nothing else is. An optional one that was `null` is left out.
    pub arguments: Map<String, Value>,
}

/// What the agent gets back.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolOutput {
    /// MCP content blocks.
    pub content: Vec<Value>,
    pub structured: Option<Value>,
}

/// The usual answer: a JSON value, also written as text.
impl From<Value> for ToolOutput {
    fn from(value: Value) -> Self {
        let text = talia_json::stringify(&value);
        Self {
            content: vec![json!({ "type": "text", "text": text })],
            structured: Some(value),
        }
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ToolError {
    /// A failure the tool declares: the agent reads `text`.
    #[error("{tag}: {text}")]
    Failure { tag: String, text: String },
    /// The arguments fit the schema and still make no sense.
    #[error("{0}")]
    InvalidArguments(String),
    /// An error result the tool shaped itself, as upstream's tools that
    /// answer with images do.
    #[error("the tool failed")]
    Result(ToolOutput),
    /// Anything else. It is logged, and the agent only learns that it happened.
    #[error("{0}")]
    Internal(String),
}

impl ToolError {
    /// A failure of a tool whose failures are results (`failureMode:
    /// "return"`): the agent reads the error as JSON. Most tools do this.
    pub fn returned<T: Serialize>(tag: &str, error: &T) -> Self {
        match talia_json::to_string(error) {
            Ok(text) => Self::Failure {
                tag: tag.to_owned(),
                text,
            },
            Err(error) => Self::Internal(error.to_string()),
        }
    }

    /// `OrchestratorMcpFailure`, the failure most tools share.
    pub fn orchestrator(code: &str, message: impl Into<String>) -> Self {
        const TAG: &str = "OrchestratorMcpFailure";
        let message: String = message.into();
        Self::returned(
            TAG,
            &json!({ "_tag": TAG, "code": code, "message": message }),
        )
    }
}

/// What a tool does. An async closure `Fn(ToolCall)` is one. The call is
/// dropped when the agent cancels it or goes away.
#[async_trait]
pub trait Tool: Send + Sync {
    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError>;
    /// Whether what it needs is there. Agents are not told of one that is not.
    fn is_available(&self) -> bool {
        true
    }
}

#[async_trait]
impl<F, Fut> Tool for F
where
    F: Fn(ToolCall) -> Fut + Send + Sync,
    Fut: Future<Output = Result<ToolOutput, ToolError>> + Send,
{
    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self(call).await
    }
}

/// The tools features added, by name.
#[derive(Default)]
pub struct Tools(pub(crate) HashMap<&'static str, Arc<dyn Tool>>);

impl Tools {
    /// Whether agents can be told of it: it is built and what it needs is
    /// there. `tool_search` and `tool_call` are the endpoint's own.
    pub(crate) fn offers(&self, name: &str) -> bool {
        name == TOOL_SEARCH
            || name == TOOL_CALL
            || self.0.get(name).is_some_and(|tool| tool.is_available())
    }

    /// Upstream's tools that are not offered.
    pub(crate) fn missing(&self) -> BTreeSet<&'static str> {
        DEFINITIONS
            .iter()
            .map(|definition| definition.name.as_str())
            .filter(|name| !self.offers(name))
            .collect()
    }
}

/// A tool that acts as the thread of the agent that calls it. Nobody else may.
struct ForAgents<T>(T);

#[async_trait]
impl<T: Tool> Tool for ForAgents<T> {
    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        call.caller.agent()?;
        self.0.call(call).await
    }

    fn is_available(&self) -> bool {
        self.0.is_available()
    }
}

/// Adds a tool that a linked environment may call as well. It checks every
/// caller itself.
pub(crate) fn add_open_tool(app: &mut Registry, name: &'static str, tool: impl Tool + 'static) {
    if app.claim_in_slot(format!("the MCP tool {name}")) {
        app.slot::<Tools>().0.insert(name, Arc::new(tool));
    }
}

/// Adds one of upstream's tools, for the agents of threads here: a call of a
/// linked environment is refused before it reaches the tool. Its description, schemas and who sees it are
/// in the crate's catalogue already; a tool is only listed once it is added.
///
/// ```
/// use serde_json::json;
/// use talia_app::Registry;
/// use talia_mcp::{ToolCall, add_tool};
///
/// fn register(app: &mut Registry) {
///     add_tool(app, "task_status", |call: ToolCall| async move {
///         let task = call.arguments["taskId"].clone();
///         Ok(json!({ "taskId": task }).into())
///     });
/// }
/// register(&mut Registry::new());
/// ```
pub fn add_tool(app: &mut Registry, name: &'static str, tool: impl Tool + 'static) {
    add_open_tool(app, name, ForAgents(tool));
}
