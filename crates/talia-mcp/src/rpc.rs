//! JSON-RPC messages and the numbers of its errors, with MCP's.

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Serialize;
use serde_json::Value;

pub const PARSE_ERROR: i32 = -32700;
pub const INVALID_REQUEST: i32 = -32600;
pub const METHOD_NOT_FOUND: i32 = -32601;
pub const INVALID_PARAMS: i32 = -32602;
pub const INTERNAL_ERROR: i32 = -32603;
pub const RESOURCE_NOT_FOUND: i32 = -32002;
pub const HEADER_MISMATCH: i32 = -32020;
pub const UNSUPPORTED_PROTOCOL_VERSION: i32 = -32022;

/// An error object, its keys in upstream's order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RpcFailure {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    /// The name of Effect's error class, which its transport writes along.
    #[serde(rename = "_tag", skip_serializing_if = "Option::is_none")]
    pub tag: Option<&'static str>,
}

impl RpcFailure {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
            tag: None,
        }
    }

    pub fn with_data(self, data: Value) -> Self {
        Self {
            data: Some(data),
            ..self
        }
    }

    pub fn tagged(self, tag: &'static str) -> Self {
        Self {
            tag: Some(tag),
            ..self
        }
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(INVALID_REQUEST, message).tagged("InvalidRequest")
    }

    pub fn invalid_params() -> Self {
        Self::new(INVALID_PARAMS, "Invalid method parameters")
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("Method not found: {method}"))
    }
}

/// `{"jsonrpc":"2.0","id":…,"result":…}`; `result` is JSON already.
pub fn success(id: &Value, result: &str) -> String {
    let id = talia_json::stringify(id);
    format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#)
}

pub fn failure(id: &Value, error: &RpcFailure) -> String {
    let id = talia_json::stringify(id);
    let error = talia_json::to_string(error).unwrap_or_default();
    format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{error}}}"#)
}

pub fn empty(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

pub fn json(status: StatusCode, body: String) -> Response {
    with_type(status, "application/json", Body::from(body))
}

/// Several messages in one answer, as server-sent events.
pub fn events(messages: &[String]) -> Response {
    let body: String = messages.iter().map(|message| event(message)).collect();
    with_type(StatusCode::OK, EVENT_STREAM, Body::from(body))
}

pub const EVENT_STREAM: &str = "text/event-stream";

pub fn event(message: &str) -> String {
    format!("data: {message}\n\n")
}

pub fn with_type(status: StatusCode, content_type: &'static str, body: Body) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}
