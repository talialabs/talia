//! `acp-mcp-call`: one tool call in one MCP session, for an agent that takes
//! the server at the start of a session but does not show its tools to its
//! model (`callAcpMcpTool`).

use hyper::Method;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt as _};

use crate::http::{Endpoint, Error, Payloads, SESSION, VERSION, header, version_of};
use crate::{AUTHORIZATION, CALL, ENDPOINT};

const PROTOCOL: &str = "2025-06-18";

/// What the command writes and the code it ends with.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub code: u8,
}

fn refused(code: u8, message: &str) -> Outcome {
    Outcome {
        stdout: String::new(),
        stderr: format!("{message}\n"),
        code,
    }
}

/// Why a call failed, with the JSON-RPC error the endpoint answered with.
struct Failure {
    message: String,
    rpc: Option<(i64, String)>,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            message: error.to_string(),
            rpc: None,
        }
    }
}

struct Session {
    endpoint: Endpoint,
    id: Option<String>,
    version: Option<String>,
    next: u64,
}

impl Session {
    fn headers(&self) -> Vec<(&'static str, &str)> {
        let id = self.id.as_deref().map(|id| (SESSION, id));
        let version = self.version.as_deref().map(|version| (VERSION, version));
        id.into_iter().chain(version).collect()
    }

    /// Sends one message and returns what answers it. What the endpoint asks
    /// meanwhile is answered: a `ping`, and no other method.
    async fn send(&mut self, message: &Value) -> Result<Vec<Value>, Failure> {
        let body = talia_json::stringify(message);
        let response = self
            .endpoint
            .send(Method::POST, &self.headers(), Some(body))
            .await?;
        if let Some(id) = header(&response, SESSION) {
            self.id = Some(id);
        }
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let message = format!("T3 Code MCP endpoint responded with HTTP {status}.");
            return Err(Failure { message, rpc: None });
        }
        let mut payloads = Payloads::of(response);
        let mut answers = Vec::new();
        while let Some(payload) = payloads.next().await? {
            if let Some(version) = version_of(&payload) {
                self.version = Some(version.to_owned());
            }
            match (payload.get("id"), payload["method"].as_str()) {
                (Some(id), Some(method)) => {
                    let reply = match method {
                        "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                        _ => {
                            let error = json!({"code": -32601, "message": "Method not found"});
                            json!({"jsonrpc": "2.0", "id": id, "error": error})
                        }
                    };
                    Box::pin(self.send(&reply)).await?;
                }
                _ => answers.push(payload),
            }
        }
        Ok(answers)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        let id = json!(format!("t3-cli-{}", self.next));
        self.next += 1;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let answers = self.send(&message).await?;
        let answer = answers.into_iter().find(|answer| answer["id"] == id);
        match answer {
            Some(answer) if answer.get("error").is_none() => Ok(answer),
            answer => {
                let error = answer.as_ref().and_then(|answer| answer.get("error"));
                let said = error.map_or_else(
                    || ".".to_owned(),
                    |error| format!(": {}", talia_json::stringify(error)),
                );
                let rpc = error.and_then(|error| {
                    let code = error["code"].as_i64()?;
                    Some((code, error["message"].as_str()?.to_owned()))
                });
                Err(Failure {
                    message: format!("T3 Code MCP {method} failed{said}"),
                    rpc,
                })
            }
        }
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Result<Option<Value>, Failure> {
        let hello = json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "t3-code-acp-cli", "version": "0.0.0"},
        });
        self.request("initialize", hello).await?;
        let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        self.send(&initialized).await?;
        let params = json!({"name": tool, "arguments": arguments});
        let mut answer = self.request("tools/call", params).await?;
        Ok(answer.get_mut("result").map(Value::take))
    }

    /// Ends the session the endpoint opened, if it did.
    async fn end(&self) {
        if self.id.is_some() {
            let headers = self.headers();
            let _ = self.endpoint.send(Method::DELETE, &headers, None).await;
        }
    }
}

/// A terminal shows both fields, where an MCP client takes one: the text that
/// only repeats the structured content is left out.
fn once(mut result: Value) -> Value {
    let Some(structured) = result.get("structuredContent") else {
        return result;
    };
    let encoded = talia_json::stringify(structured);
    if let Some(content) = result.get_mut("content").and_then(Value::as_array_mut) {
        content.retain(|part| {
            !(part["type"] == "text" && part["text"].as_str() == Some(encoded.as_str()))
        });
    }
    result
}

/// One line, never a stack: agents pipe and cut what a terminal says.
fn one_line(message: &str) -> String {
    if !message.contains('\n') {
        return message.to_owned();
    }
    let lines: Vec<&str> = message.split('\n').collect();
    let last = lines.len() - 1;
    let lines: Vec<&str> = lines
        .iter()
        .enumerate()
        .map(|(at, line)| {
            let line = if at > 0 { line.trim_start() } else { line };
            if at < last { line.trim_end() } else { line }
        })
        .filter(|line| !line.is_empty())
        .collect();
    lines.join(" ")
}

/// Runs the command with `args` after its name; `-` for the arguments reads
/// them from `stdin`, as Windows PowerShell strips quotes from an argument.
pub async fn run(
    endpoint: Option<String>,
    authorization: Option<String>,
    args: Vec<String>,
    mut stdin: impl AsyncRead + Unpin,
) -> Outcome {
    let (Some(endpoint), Some(authorization)) = (endpoint, authorization) else {
        return refused(
            2,
            &format!("{CALL} requires {ENDPOINT} and {AUTHORIZATION}."),
        );
    };
    let (Some(tool), Some(arguments)) = (args.first(), args.get(1)) else {
        let message =
            format!("{CALL} requires <tool> and <arguments-json>, or - to read it from stdin.");
        return refused(2, &message);
    };
    let arguments = if arguments == "-" {
        let mut bytes = Vec::new();
        if let Err(error) = stdin.read_to_end(&mut bytes).await {
            return refused(2, &format!("{CALL} could not read its arguments: {error}"));
        }
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        arguments.clone()
    };
    let Ok(arguments) = serde_json::from_str::<Value>(&arguments) else {
        return refused(2, &format!("{CALL} arguments must be valid JSON."));
    };
    if !arguments.is_object() {
        return refused(2, &format!("{CALL} arguments must be a JSON object."));
    }
    let called = match Endpoint::new(&endpoint, &authorization) {
        Ok(endpoint) => {
            let mut session = Session {
                endpoint,
                id: None,
                version: None,
                next: 0,
            };
            let called = session.call(tool, arguments).await;
            session.end().await;
            called
        }
        Err(error) => Err(error.into()),
    };
    match called {
        Ok(result) => Outcome {
            stdout: match result {
                Some(result) => format!("{}\n", talia_json::stringify(&once(result))),
                None => "undefined\n".to_owned(),
            },
            stderr: String::new(),
            code: 0,
        },
        Err(failure) => {
            let missing = format!("Tool '{tool}' not found");
            let message = if failure.rpc == Some((-32602, missing)) {
                format!(
                    "{CALL}: Tool '{tool}' not found. This command reaches only T3 Code's own tools; tools of other MCP servers are not served here."
                )
            } else {
                format!("{CALL} {tool} failed: {}", one_line(&failure.message))
            };
            refused(1, &message)
        }
    }
}
