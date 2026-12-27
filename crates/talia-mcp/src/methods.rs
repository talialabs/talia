//! What each MCP method answers, in both protocol versions
//! (`mcpProtocol/v2025_06_18.ts`, `v2026_07_28.ts`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use serde_json::{Map, Value, json};

use talia_milestones::Hub;
use talia_provider::McpSessions;

use crate::caller::Caller;
use crate::catalogue::{DEFINITIONS, Definition, OWN};
use crate::events;
use crate::exposure::{Loaded, Mode, TOOL_CALL, TOOL_SEARCH};
use crate::kept;
use crate::rpc::{INVALID_PARAMS, METHOD_NOT_FOUND, RESOURCE_NOT_FOUND, RpcFailure};
use crate::tool::{ToolCall, ToolError, ToolOutput, Tools};
use crate::words;

/// The order upstream names them in.
pub const VERSIONS: [&str; 2] = [Protocol::Sessions.version(), Protocol::Stateless.version()];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// 2025-06-18: `initialize` starts a session.
    Sessions,
    /// 2026-07-28: every request says who sends it.
    Stateless,
}

impl Protocol {
    pub const fn version(self) -> &'static str {
        match self {
            Self::Sessions => "2025-06-18",
            Self::Stateless => "2026-07-28",
        }
    }
}

/// What agents of threads here are told apart from the others (`words.rs`).
const SERVER_NAME: &str = "T3 Code";

/// The tools upstream registers apart because they answer with images, and what
/// their errors call the work they did.
fn image_operation(tool: &str) -> Option<&'static str> {
    match tool {
        "html_preview" => Some("preview"),
        "device_screenshot" => Some("screenshot"),
        _ => None,
    }
}

/// How such a tool fails (`imageToolFailure`).
pub(crate) fn image_failure(operation: &str, tag: &str, message: &str) -> ToolOutput {
    let error = json!({
        "_tag": tag, "operation": operation, "failureCount": 1, "message": message,
    });
    ToolOutput {
        content: vec![json!({ "type": "text", "text": message })],
        structured: Some(json!({ "error": error })),
    }
}

/// Marks a result that is an error of the tool.
const TOOL_ERROR: &str = "website.effect/toolError";
const INTERNAL_TOOL_ERROR: &str = "Tool execution failed due to an internal server error.";

/// The methods a stateless request may name. Any other is refused before it
/// is looked at.
const STATELESS_METHODS: [&str; 19] = [
    "server/discover",
    "completion/complete",
    "prompts/get",
    "prompts/list",
    "resources/list",
    "resources/templates/list",
    "resources/read",
    "subscriptions/listen",
    "tools/call",
    "tools/list",
    "notifications/cancelled",
    "skills/list",
    "skills/get",
    "resources/directory/read",
    "events/list",
    "events/poll",
    "events/stream",
    "events/subscribe",
    "events/unsubscribe",
];

pub fn is_stateless_method(method: &str) -> bool {
    STATELESS_METHODS.contains(&method)
}

pub(crate) fn server_info(version: &str, caller: &Caller) -> Value {
    let name = match caller.reads_talias_names() {
        true => talia_agent_names::SERVER,
        false => SERVER_NAME,
    };
    json!({ "name": name, "version": version })
}

/// Answers the methods for one server.
pub struct Methods<'a> {
    pub protocol: Protocol,
    pub tools: &'a Tools,
    pub caller: &'a Arc<Caller>,
    pub loaded: &'a Loaded,
    /// Where the answers are kept for the adapters.
    pub sessions: &'a McpSessions,
    /// Set when a search listed more tools to the caller.
    pub list_changed: AtomicBool,
    pub server_version: &'a str,
    /// What `events/*` reads. Without it there are no events.
    pub hub: Option<&'a Arc<Hub>>,
}

/// Why a call of a tool has no result.
pub(crate) enum Refused {
    /// No such tool, or none this caller is shown.
    Unknown(String),
    InvalidArguments(String),
}

/// A result, as JSON.
type Answer = Result<String, RpcFailure>;

/// The answer to `initialize`.
pub fn initialize(params: &Value, server_version: &str, caller: &Caller) -> Answer {
    let client = &params["clientInfo"];
    if !params["protocolVersion"].is_string()
        || !params["capabilities"].is_object()
        || !client["name"].is_string()
        || !client["version"].is_string()
    {
        return Err(RpcFailure::invalid_params());
    }
    Ok(talia_json::stringify(&json!({
        "protocolVersion": Protocol::Sessions.version(),
        "capabilities": { "logging": {}, "tools": { "listChanged": true }, "completions": {} },
        "serverInfo": server_info(server_version, caller),
    })))
}

/// A text parameter that has to be there.
fn text<'a>(params: &'a Value, name: &str) -> Result<&'a str, RpcFailure> {
    params[name].as_str().ok_or_else(RpcFailure::invalid_params)
}

/// Nothing here has a second page.
fn no_cursor(params: &Value) -> Result<(), RpcFailure> {
    match &params["cursor"] {
        Value::Null => Ok(()),
        Value::String(_) => Err(RpcFailure::new(INVALID_PARAMS, "Unknown cursor")),
        _ => Err(RpcFailure::invalid_params()),
    }
}

#[derive(Serialize)]
pub(crate) struct CallResult {
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    meta: Option<Map<String, Value>>,
    #[serde(rename = "resultType", skip_serializing_if = "Option::is_none")]
    result_type: Option<&'static str>,
    pub(crate) content: Vec<Value>,
    #[serde(rename = "structuredContent", skip_serializing_if = "Option::is_none")]
    pub(crate) structured: Option<Value>,
    #[serde(rename = "isError")]
    pub(crate) is_error: bool,
}

impl CallResult {
    fn error(text: String, about: Value) -> Self {
        let mut meta = Map::new();
        meta.insert(TOOL_ERROR.to_owned(), about);
        Self {
            meta: Some(meta),
            result_type: None,
            content: vec![json!({ "type": "text", "text": text })],
            structured: None,
            is_error: true,
        }
    }
}

impl CallResult {
    fn failed(output: ToolOutput) -> Self {
        Self {
            is_error: true,
            ..output.into()
        }
    }
}

impl From<ToolOutput> for CallResult {
    fn from(output: ToolOutput) -> Self {
        Self {
            meta: None,
            result_type: None,
            content: output.content,
            structured: output.structured,
            is_error: false,
        }
    }
}

/// What a tool answered, and whether that is a failure. `None` for a failure
/// that is no result of the tool's.
fn answer_of(result: &Result<ToolOutput, ToolError>) -> Option<(&ToolOutput, bool)> {
    match result {
        Ok(output) => Some((output, false)),
        Err(ToolError::Result(output)) => Some((output, true)),
        Err(_) => None,
    }
}

impl Methods<'_> {
    /// The tools this caller can call.
    fn callable(&self) -> impl Iterator<Item = &'static Definition> {
        DEFINITIONS.iter().chain(OWN.iter()).filter(|definition| {
            self.tools.offers(&definition.name) && self.caller.sees(definition.listed_to)
        })
    }

    fn is_listed(&self, tool: &str) -> bool {
        let caller = self.caller;
        { self.loaded }.is_listed(caller.namespace(), caller.exposure, tool)
    }

    pub async fn answer(&self, method: &str, params: &Value) -> Answer {
        match method {
            "ping" if self.protocol == Protocol::Sessions => Ok("{}".to_owned()),
            "server/discover" if self.protocol == Protocol::Stateless => Ok(self.discover()),
            "tools/list" => {
                no_cursor(params)?;
                let talias = self.caller.reads_talias_names();
                let listed = self.callable().filter(|tool| self.is_listed(&tool.name));
                let tools = listed.map(|definition| match self.protocol {
                    Protocol::Sessions => definition.view(talias).json_2025.as_str(),
                    Protocol::Stateless => definition.view(talias).json.as_str(),
                });
                let tools: Vec<&str> = tools.collect();
                Ok(self.list("tools", &tools.join(",")))
            }
            "tools/call" => self.call(params).await,
            "resources/list" => {
                no_cursor(params)?;
                Ok(self.list("resources", ""))
            }
            "resources/templates/list" => {
                no_cursor(params)?;
                Ok(self.list("resourceTemplates", ""))
            }
            "resources/read" => {
                let uri = text(params, "uri")?;
                let message = format!("Resource '{uri}' not found");
                Err(match self.protocol {
                    Protocol::Sessions => RpcFailure::new(RESOURCE_NOT_FOUND, message),
                    Protocol::Stateless => {
                        RpcFailure::new(INVALID_PARAMS, message).with_data(json!({ "uri": uri }))
                    }
                })
            }
            // The transport makes it 404.
            "prompts/list" if self.protocol == Protocol::Stateless => {
                Err(RpcFailure::new(METHOD_NOT_FOUND, "Method not found"))
            }
            "prompts/list" => {
                no_cursor(params)?;
                Ok(self.list("prompts", ""))
            }
            "prompts/get" => {
                let name = text(params, "name")?;
                let message = format!("Prompt '{name}' not found");
                Err(RpcFailure::new(INVALID_PARAMS, message))
            }
            "completion/complete" => {
                let (reference, argument) = (&params["ref"], &params["argument"]);
                if !reference.is_object() || !argument.is_object() {
                    return Err(RpcFailure::invalid_params());
                }
                Err(RpcFailure::new(
                    INVALID_PARAMS,
                    "Unknown completion reference or argument",
                ))
            }
            // Nobody is sent log messages, so the level changes nothing.
            "logging/setLevel" if self.protocol == Protocol::Sessions => {
                match text(params, "level")? {
                    "debug" | "info" | "notice" | "warning" | "error" | "critical" | "alert"
                    | "emergency" => Ok("{}".to_owned()),
                    _ => Err(RpcFailure::invalid_params()),
                }
            }
            "resources/subscribe" | "resources/unsubscribe"
                if self.protocol == Protocol::Sessions =>
            {
                text(params, "uri")?;
                Err(RpcFailure::new(
                    METHOD_NOT_FOUND,
                    "Resource subscriptions are not supported",
                ))
            }
            "events/list" if self.protocol == Protocol::Stateless => {
                no_cursor(params)?;
                let types = events::listed(self.hub.map(Arc::as_ref), self.caller);
                Ok(format!("{{{},\"events\":[{types}]}}", self.complete()))
            }
            "events/poll" if self.protocol == Protocol::Stateless => {
                let polled = events::poll(self.hub, self.caller, params)?;
                Ok(format!("{{{},{polled}}}", self.complete()))
            }
            _ => Err(RpcFailure::method_not_found(method)),
        }
    }

    /// The members every 2026-07-28 result starts with.
    pub(crate) fn complete(&self) -> String {
        let info = talia_json::stringify(&server_info(self.server_version, self.caller));
        format!(
            r#""_meta":{{"io.modelcontextprotocol/serverInfo":{info}}},"resultType":"complete""#
        )
    }

    fn list(&self, key: &str, items: &str) -> String {
        match self.protocol {
            Protocol::Sessions => format!(r#"{{"{key}":[{items}]}}"#),
            Protocol::Stateless => format!(
                r#"{{{},"ttlMs":0,"cacheScope":"private","{key}":[{items}]}}"#,
                self.complete()
            ),
        }
    }

    fn discover(&self) -> String {
        let rest = json!({
            "supportedVersions": VERSIONS,
            "capabilities": {
                "logging": {},
                "completions": {},
                "tools": { "listChanged": true },
                "extensions": { "io.modelcontextprotocol/events": {} },
                "events": {},
            },
        });
        let rest = talia_json::stringify(&rest);
        format!(
            r#"{{{},"ttlMs":0,"cacheScope":"private",{}"#,
            self.complete(),
            &rest[1..]
        )
    }

    async fn call(&self, params: &Value) -> Answer {
        let name = text(params, "name")?;
        let arguments = match &params["arguments"] {
            Value::Null => Map::new(),
            Value::Object(arguments) => arguments.clone(),
            _ => return Err(RpcFailure::invalid_params()),
        };
        // The agents of threads here have talia's names for the tools, and those
        // from before the renaming upstream's; from here on it is upstream's.
        let talias = self.caller.reads_talias_names();
        let name = match talias {
            true => talia_agent_names::stored(name),
            false => name,
        };
        let answered = self.run(name, arguments).await;
        let answered = match talias {
            true => words::for_agent(name, answered),
            false => answered,
        };
        let mut result = match answered {
            Ok(result) => result,
            Err(Refused::Unknown(message)) => {
                return Err(RpcFailure::new(INVALID_PARAMS, message));
            }
            Err(Refused::InvalidArguments(message)) => match self.protocol {
                Protocol::Sessions => return Err(RpcFailure::new(INVALID_PARAMS, message)),
                Protocol::Stateless => {
                    CallResult::error(message, json!({ "kind": "invalidInput" }))
                }
            },
        };
        // A tool that asked a client without a session for input is answered
        // with the request in place of its result.
        let asked = self
            .caller
            .input
            .as_ref()
            .and_then(|input| input.take_asked());
        if let Some((requests, state)) = asked {
            let rest = json!({ "inputRequests": requests, "requestState": state });
            let rest = talia_json::stringify(&rest);
            let info = talia_json::stringify(&server_info(self.server_version, self.caller));
            return Ok(format!(
                r#"{{"_meta":{{"io.modelcontextprotocol/serverInfo":{info}}},"resultType":"input_required",{}"#,
                &rest[1..]
            ));
        }
        if self.protocol == Protocol::Stateless {
            let mut meta = Map::new();
            meta.insert(
                "io.modelcontextprotocol/serverInfo".to_owned(),
                server_info(self.server_version, self.caller),
            );
            meta.extend(result.meta.take().unwrap_or_default());
            result.meta = Some(meta);
            result.result_type = Some("complete");
        }
        Ok(talia_json::to_string(&result).unwrap_or_default())
    }

    async fn run(&self, name: &str, arguments: Map<String, Value>) -> Result<CallResult, Refused> {
        if name == TOOL_CALL && self.callable().any(|definition| definition.name == name) {
            return Box::pin(self.call_by_name(arguments)).await;
        }
        // An agent that has the name from elsewhere is told why.
        if name == "t3_feedback" && !self.caller.feedback_offered && !self.caller.agent_feedback {
            return Err(Refused::Unknown(
                "Tool 't3_feedback' is not available here: this server sends feedback to nobody."
                    .to_owned(),
            ));
        }
        let Some(definition) = self.callable().find(|definition| definition.name == name) else {
            return Err(Refused::Unknown(format!("Tool '{name}' not found")));
        };
        let refused = |problem| {
            Refused::InvalidArguments(format!("Invalid parameters for tool '{name}': {problem}"))
        };
        let kept = kept::Call::begin(self.sessions, self.caller, &arguments);
        let checked = definition.check(arguments);
        if let (true, Some(kept)) = (checked.is_err(), &kept) {
            kept.refused(name);
        }
        let arguments = match checked {
            Ok(arguments) => arguments,
            Err(problem) => match (image_operation(name), refused(problem)) {
                (Some(operation), Refused::InvalidArguments(message)) => {
                    let message = format!("Toolkit.{name}.handle: {message}");
                    let failure = image_failure(operation, "AiError", &message);
                    return Ok(CallResult::failed(failure));
                }
                (_, refused) => return Err(refused),
            },
        };
        let result = match self.tools.0.get(name) {
            Some(tool) => {
                let caller = Arc::clone(self.caller);
                let checked = kept.is_some().then(|| arguments.clone());
                let result = tool.call(ToolCall { caller, arguments }).await;
                if let Some(kept) = kept {
                    kept.answered(name, checked.as_ref(), answer_of(&result));
                }
                result
            }
            None => Ok(self.search(&arguments)),
        };
        match result {
            Ok(output) => Ok(output.into()),
            Err(ToolError::Failure { tag, text }) => Ok(CallResult::error(
                text,
                json!({ "kind": "failure", "tag": tag }),
            )),
            Err(ToolError::InvalidArguments(problem)) => Err(refused(problem)),
            Err(ToolError::Result(output)) => Ok(CallResult::failed(output)),
            Err(ToolError::Internal(error)) => {
                tracing::error!(tool = name, error, "an MCP tool failed");
                let about = json!({ "kind": "internal" });
                Ok(CallResult::error(INTERNAL_TOOL_ERROR.to_owned(), about))
            }
        }
    }

    /// `tool_search`.
    fn search(&self, arguments: &Map<String, Value>) -> ToolOutput {
        let query = arguments.get("query").and_then(Value::as_str);
        let mode = self.caller.exposure.mode;
        let found = self.loaded.search(
            self.caller.namespace(),
            mode,
            query.unwrap_or_default(),
            self.caller.reads_talias_names(),
            self.callable(),
        );
        if !found.is_empty() && mode != Some(Mode::Proxy) {
            self.list_changed.store(true, Ordering::Relaxed);
        }
        json!({ "tools": found }).into()
    }

    /// `tool_call`: any other tool, by name, for agents whose list of tools
    /// cannot change while they work.
    async fn call_by_name(&self, mut arguments: Map<String, Value>) -> Result<CallResult, Refused> {
        let invalid = |message: &str| Err(Refused::InvalidArguments(message.to_owned()));
        let name = arguments.get("name").and_then(Value::as_str);
        let name = talia_prims::js::trim(name.unwrap_or_default());
        let talias = self.caller.reads_talias_names();
        let name = match talias {
            true => talia_agent_names::stored(name),
            false => name,
        };
        let name = name.to_owned();
        if name.is_empty() {
            return invalid("name is required.");
        }
        if name == TOOL_CALL || name == TOOL_SEARCH {
            return invalid(&format!("Cannot invoke '{name}' via tool_call."));
        }
        let mut arguments = match arguments.shift_remove("arguments") {
            None => Map::new(),
            Some(Value::Object(arguments)) => arguments,
            Some(_) => return invalid("arguments must be a JSON object."),
        };
        let definition = self.callable().find(|definition| definition.name == name);
        let schema = definition.map(|definition| &definition.view(talias).input_schema);
        // Antigravity wants one on every call, and models copy it in here.
        let summary = "toolSummary";
        if schema.is_none_or(|schema| schema["properties"].get(summary).is_none()) {
            arguments.shift_remove(summary);
        }
        match (self.run(&name, arguments).await, schema) {
            (Err(Refused::InvalidArguments(message)), Some(schema)) => {
                let schema = talia_json::stringify(schema);
                let text = format!("{message}\nExpected inputSchema: {schema}");
                Ok(CallResult {
                    meta: None,
                    result_type: None,
                    content: vec![json!({ "type": "text", "text": text })],
                    structured: None,
                    is_error: true,
                })
            }
            (result, _) => result,
        }
    }
}
