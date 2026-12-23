//! One initialized MCP session over the server's `/mcp`
//! (`mcpToolSession` of `AcpMcpStdioBridge.ts`).

use std::sync::Arc;

use axum::http::{Method, header};
use serde_json::{Value, json};
use talia_prims::Clock;

use crate::http::{self, HttpError};

const PROTOCOL_VERSION: &str = "2025-06-18";

#[derive(Debug)]
pub(crate) struct CallError {
    pub message: String,
    /// The JSON-RPC error, when the server answered with one.
    pub rpc: Option<(i64, String)>,
}

impl CallError {
    /// The server words an unknown or hidden tool exactly this way.
    pub(crate) fn unknown_words(tool: &str) -> String {
        format!("Tool '{tool}' not found")
    }

    pub(crate) fn unknown(tool: &str) -> Self {
        let message = Self::unknown_words(tool);
        Self {
            // JSON-RPC's invalid params.
            rpc: Some((-32602, message.clone())),
            message,
        }
    }
}

impl From<HttpError> for CallError {
    fn from(error: HttpError) -> Self {
        Self {
            message: error.to_string(),
            rpc: None,
        }
    }
}

pub(crate) struct Session {
    clock: Arc<dyn Clock>,
    pub origin: String,
    authorization: String,
    session_id: Option<String>,
    protocol: Option<String>,
    next_id: u64,
}

/// The JSON-RPC messages of an answer: a JSON body, or the `data:` of each
/// event of a stream.
fn messages(event_stream: bool, body: &str) -> Vec<Value> {
    if !event_stream {
        return match serde_json::from_str::<Value>(body) {
            Ok(Value::Array(messages)) => messages,
            Ok(message) => vec![message],
            Err(_) => Vec::new(),
        };
    }
    let mut messages = Vec::new();
    let mut data = String::new();
    for line in body.lines().chain([""]) {
        if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        } else if line.is_empty() && !data.is_empty() {
            if let Ok(message) = serde_json::from_str(&data) {
                messages.push(message);
            }
            data.clear();
        }
    }
    messages
}

impl Session {
    fn headers(&self) -> Vec<(&str, &str)> {
        let mut headers = vec![
            (
                header::ACCEPT.as_str(),
                "application/json, text/event-stream",
            ),
            (header::CONTENT_TYPE.as_str(), "application/json"),
            (header::AUTHORIZATION.as_str(), self.authorization.as_str()),
        ];
        if let Some(id) = &self.session_id {
            headers.push(("mcp-session-id", id));
        }
        if let Some(version) = &self.protocol {
            headers.push(("mcp-protocol-version", version));
        }
        headers
    }

    async fn send(&mut self, message: &Value) -> Result<Vec<Value>, CallError> {
        let body = serde_json::to_vec(message).map_err(|error| CallError {
            message: error.to_string(),
            rpc: None,
        })?;
        let answer = http::request(
            &*self.clock,
            &self.origin,
            Method::POST,
            "/mcp",
            &self.headers(),
            Some(body),
        )
        .await?;
        if let Some(id) = answer.headers.get("mcp-session-id")
            && let Ok(id) = id.to_str()
        {
            self.session_id = Some(id.to_owned());
        }
        if !answer.status.is_success() {
            return Err(CallError {
                message: format!(
                    "talia's MCP endpoint responded with HTTP {}.",
                    answer.status.as_u16()
                ),
                rpc: None,
            });
        }
        let event_stream = answer
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|kind| kind.to_str().ok())
            .is_some_and(|kind| kind.starts_with("text/event-stream"));
        Ok(messages(
            event_stream,
            &String::from_utf8_lossy(&answer.body),
        ))
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, CallError> {
        let id = format!("talia-cli-{}", self.next_id);
        self.next_id += 1;
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let answers = self.send(&message).await?;
        let envelope = answers
            .into_iter()
            .find(|answer| answer.get("id").and_then(Value::as_str) == Some(id.as_str()));
        let failed = |rpc: Option<&Value>| CallError {
            message: match rpc {
                Some(error) => format!("talia's MCP {method} failed: {error}"),
                None => format!("talia's MCP {method} failed."),
            },
            rpc: rpc.and_then(|error| {
                let code = error.get("code")?.as_i64()?;
                Some((code, error.get("message")?.as_str()?.to_owned()))
            }),
        };
        let Some(mut envelope) = envelope else {
            return Err(failed(None));
        };
        if let Some(error) = envelope.get("error") {
            return Err(failed(Some(error)));
        }
        Ok(envelope
            .get_mut("result")
            .map(Value::take)
            .unwrap_or_default())
    }

    /// Signs the session in to the endpoint. [`Session::end`] it afterwards.
    pub(crate) async fn open(
        clock: Arc<dyn Clock>,
        origin: String,
        token: &str,
        client_name: &str,
    ) -> Result<Self, CallError> {
        let mut session = Self {
            clock,
            origin,
            authorization: format!("Bearer {token}"),
            session_id: None,
            protocol: None,
            next_id: 0,
        };
        let initialized = session
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": { "name": client_name, "version": "0.0.0" },
                }),
            )
            .await?;
        session.protocol = initialized
            .get("protocolVersion")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let told = session
            .send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        if let Err(error) = told {
            session.end().await;
            return Err(error);
        }
        Ok(session)
    }

    /// The `CallToolResult` of a tool.
    pub(crate) async fn call(&mut self, tool: &str, arguments: Value) -> Result<Value, CallError> {
        let params = json!({ "name": tool, "arguments": arguments });
        self.request("tools/call", params).await
    }

    pub(crate) async fn end(self) {
        if self.session_id.is_some() {
            let headers = self.headers();
            let path = "/mcp";
            let _ = http::request(
                &*self.clock,
                &self.origin,
                Method::DELETE,
                path,
                &headers,
                None,
            )
            .await;
        }
    }
}
