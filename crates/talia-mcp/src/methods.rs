//! What each MCP method answers, in both protocol versions
//! (`mcpProtocol/v2025_06_18.ts`, `v2026_07_28.ts`).

use std::sync::Arc;

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::arguments;
use crate::caller::Caller;
use crate::catalogue::{DEFINITIONS, Definition};
use crate::rpc::{INVALID_PARAMS, METHOD_NOT_FOUND, RESOURCE_NOT_FOUND, RpcFailure};
use crate::tool::{ToolCall, ToolError, ToolOutput, Tools};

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

const SERVER_NAME: &str = "T3 Code";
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

fn server_info(version: &str) -> Value {
    json!({ "name": SERVER_NAME, "version": version })
}

/// Answers the methods for one server.
pub struct Methods<'a> {
    pub protocol: Protocol,
    pub tools: &'a Tools,
    pub caller: &'a Arc<Caller>,
    pub server_version: &'a str,
}

/// A result, as JSON.
type Answer = Result<String, RpcFailure>;

/// The answer to `initialize`.
pub fn initialize(params: &Value, server_version: &str) -> Answer {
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
        "serverInfo": server_info(server_version),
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
struct CallResult {
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    meta: Option<Map<String, Value>>,
    #[serde(rename = "resultType", skip_serializing_if = "Option::is_none")]
    result_type: Option<&'static str>,
    content: Vec<Value>,
    #[serde(rename = "structuredContent", skip_serializing_if = "Option::is_none")]
    structured: Option<Value>,
    #[serde(rename = "isError")]
    is_error: bool,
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

impl Methods<'_> {
    /// The tools this caller is shown, in the order they are listed.
    fn listed(&self) -> impl Iterator<Item = &'static Definition> {
        DEFINITIONS.iter().filter(|definition| {
            self.tools.0.contains_key(definition.name.as_str())
                && self.caller.sees(definition.listed_to)
        })
    }

    pub async fn answer(&self, method: &str, params: &Value) -> Answer {
        match method {
            "ping" if self.protocol == Protocol::Sessions => Ok("{}".to_owned()),
            "server/discover" if self.protocol == Protocol::Stateless => Ok(self.discover()),
            "tools/list" => {
                no_cursor(params)?;
                let tools = self.listed().map(|definition| match self.protocol {
                    Protocol::Sessions => definition.json_2025.as_str(),
                    Protocol::Stateless => definition.json.as_str(),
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
            // The events upstream has are not for agents of threads.
            "events/list" if self.protocol == Protocol::Stateless => {
                Ok(format!("{{{},\"events\":[]}}", self.complete()))
            }
            _ => Err(RpcFailure::method_not_found(method)),
        }
    }

    /// The first members of every complete stateless result.
    fn complete(&self) -> String {
        let info = talia_json::stringify(&server_info(self.server_version));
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
        let definition = self.listed().find(|definition| definition.name == name);
        let Some((definition, tool)) =
            definition.and_then(|definition| Some((definition, self.tools.0.get(name)?)))
        else {
            let message = format!("Tool '{name}' not found");
            return Err(RpcFailure::new(INVALID_PARAMS, message));
        };
        let result = match arguments::check(&definition.input_schema, arguments) {
            Ok(arguments) => {
                let caller = Arc::clone(self.caller);
                tool.call(ToolCall { caller, arguments }).await
            }
            Err(problem) => Err(ToolError::InvalidArguments(format!(
                "Invalid parameters for tool '{name}': {problem}"
            ))),
        };
        let mut result = match result {
            Ok(output) => CallResult::from(output),
            Err(ToolError::Failure { tag, text }) => {
                CallResult::error(text, json!({ "kind": "failure", "tag": tag }))
            }
            Err(ToolError::InvalidArguments(message)) => match self.protocol {
                Protocol::Sessions => return Err(RpcFailure::new(INVALID_PARAMS, message)),
                Protocol::Stateless => {
                    CallResult::error(message, json!({ "kind": "invalidInput" }))
                }
            },
            Err(ToolError::Internal(error)) => {
                tracing::error!(tool = name, error, "an MCP tool failed");
                let about = json!({ "kind": "internal" });
                CallResult::error(INTERNAL_TOOL_ERROR.to_owned(), about)
            }
        };
        if self.protocol == Protocol::Stateless {
            let mut meta = Map::new();
            meta.insert(
                "io.modelcontextprotocol/serverInfo".to_owned(),
                server_info(self.server_version),
            );
            meta.extend(result.meta.take().unwrap_or_default());
            result.meta = Some(meta);
            result.result_type = Some("complete");
        }
        Ok(talia_json::to_string(&result).unwrap_or_default())
    }
}
