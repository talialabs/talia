//! Effect's `RpcMessage` envelopes: reading what clients send, as `RpcServer`
//! reads it, and writing what it answers.

use std::sync::Arc;

use serde_json::{Map, Number, Value};

use crate::router::{Failure, Trace};

/// The id a client gave a request. Upstream accepts numbers and strings, and
/// `1` and `"1"` are different requests.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RequestId {
    Number(Number),
    String(Arc<str>),
    /// A request sent with `isNotification`, which gets no reply and whose own
    /// id is not looked at.
    Notification(u64),
}

impl RequestId {
    /// The id in `value`, if it is one.
    fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => Some(Self::Number(as_javascript(number))),
            Value::String(string) => Some(Self::String(string.as_str().into())),
            _ => None,
        }
    }

    fn to_value(&self) -> Value {
        match self {
            Self::Number(number) => Value::Number(number.clone()),
            Self::String(string) => Value::String(string.to_string()),
            Self::Notification(_) => Value::Null,
        }
    }
}

/// The number JavaScript would hold, so that `2.0`, `2e0` and `2` are one id
/// and it is written back as `2`.
fn as_javascript(number: &Number) -> Number {
    const EXACT: f64 = 9_007_199_254_740_992.0;
    match number.as_f64() {
        Some(value) if value.fract() == 0.0 && value.abs() <= EXACT => {
            #[allow(clippy::cast_possible_truncation)]
            let whole = value as i64;
            Number::from(whole)
        }
        Some(value) => Number::from_f64(value).unwrap_or_else(|| number.clone()),
        None => number.clone(),
    }
}

/// One message from a client.
#[derive(Debug)]
pub(crate) enum Incoming {
    Request(Box<Request>),
    Ack(Option<RequestId>),
    Interrupt(Option<RequestId>),
    Eof,
    Ping,
    /// Anything with another `_tag`, or none, as JavaScript prints that tag.
    Unknown(String),
}

#[derive(Debug)]
pub(crate) struct Request {
    pub(crate) notification: bool,
    pub(crate) discard: bool,
    /// `Err` holds the id as JavaScript prints it.
    pub(crate) id: Result<RequestId, String>,
    /// `Err` holds a tag that is not a string, as JavaScript prints it.
    pub(crate) tag: Result<String, String>,
    pub(crate) payload: Value,
    /// `None` when upstream would call the headers invalid.
    pub(crate) headers: Option<Vec<(String, String)>>,
    pub(crate) trace: Option<Trace>,
}

impl Incoming {
    /// Reads a decoded message. `None` is a `null` message, which crashes
    /// upstream's read loop.
    pub(crate) fn read(message: Value) -> Option<Self> {
        let mut fields = match message {
            Value::Null => return None,
            Value::Object(fields) => fields,
            _ => return Some(Self::Unknown("undefined".to_owned())),
        };
        let tag = fields.get("_tag").and_then(Value::as_str);
        Some(match tag {
            Some("Request") => Self::Request(Box::new(Request::read(&mut fields))),
            Some("Ack") => Self::Ack(fields.get("requestId").and_then(RequestId::read)),
            Some("Interrupt") => Self::Interrupt(fields.get("requestId").and_then(RequestId::read)),
            Some("Eof") => Self::Eof,
            Some("Ping") => Self::Ping,
            _ => Self::Unknown(printed(fields.get("_tag"))),
        })
    }
}

impl Request {
    fn read(fields: &mut Map<String, Value>) -> Self {
        let id = match fields.get("id") {
            Some(value) => RequestId::read(value).ok_or_else(|| printed(Some(value))),
            None => Err(printed(None)),
        };
        let tag = match fields.remove("tag") {
            None => Ok(String::new()),
            Some(Value::String(tag)) => Ok(tag),
            Some(other) => Err(printed(Some(&other))),
        };
        let trace = match (fields.get("traceId"), fields.get("spanId")) {
            (Some(Value::String(trace_id)), Some(Value::String(span_id))) => Some(Trace {
                trace_id: trace_id.clone(),
                span_id: span_id.clone(),
                sampled: fields.get("sampled").and_then(Value::as_bool),
            }),
            _ => None,
        };
        Self {
            notification: fields.get("isNotification") == Some(&Value::Bool(true)),
            discard: fields.get("discard") == Some(&Value::Bool(true)),
            id,
            tag,
            headers: fields.remove("headers").and_then(read_headers),
            payload: fields.remove("payload").unwrap_or(Value::Null),
            trace,
        }
    }
}

/// The pairs `Headers.fromInput` accepts after the upgrade's headers have been
/// put in front of them with `concat`.
fn read_headers(headers: Value) -> Option<Vec<(String, String)>> {
    let entries = match headers {
        Value::Array(entries) => entries,
        // `concat` appends a string whole, and it destructures into two
        // characters.
        string @ Value::String(_) => vec![string],
        _ => return None,
    };
    entries
        .into_iter()
        .map(|entry| match entry {
            Value::Array(pair) => {
                let mut pair = pair.into_iter();
                match pair.next() {
                    Some(Value::String(name)) => {
                        let value = pair.next();
                        Some((name, as_header_value(value)))
                    }
                    _ => None,
                }
            }
            Value::String(string) => {
                let mut characters = string.chars();
                let name = characters.next()?.to_string();
                let value = characters.next().map(String::from).unwrap_or_default();
                Some((name, value))
            }
            _ => None,
        })
        .collect()
}

fn as_header_value(value: Option<Value>) -> String {
    match value {
        Some(Value::String(value)) => value,
        value => printed(value.as_ref()),
    }
}

/// `String(value)` as JavaScript gives it, where `None` is `undefined`.
pub(crate) fn printed(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::String(string)) => string.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                item => printed(Some(item)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
        Some(scalar) => talia_json::stringify(scalar),
    }
}

/// How a request ended.
#[derive(Debug)]
pub(crate) enum Exit {
    Success(Value),
    Failure(Failure),
    Interrupt,
}

pub(crate) const PONG: &str = r#"{"_tag":"Pong"}"#;

/// The `fiberId` of an interrupt exit. Upstream sends the id of the fiber that
/// read the `Interrupt`; no client looks at it.
const INTERRUPTOR: &str = "0";

pub(crate) fn chunk(id: &RequestId, values: &[Value]) -> String {
    let mut text = format!(
        r#"{{"_tag":"Chunk","requestId":{},"values":["#,
        talia_json::stringify(&id.to_value())
    );
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        text.push_str(&talia_json::stringify(value));
    }
    text.push_str("]}");
    text
}

pub(crate) fn exit(id: &RequestId, exit: &Exit) -> String {
    let id = talia_json::stringify(&id.to_value());
    let exit = match exit {
        Exit::Success(value) => {
            format!(
                r#"{{"_tag":"Success","value":{}}}"#,
                talia_json::stringify(value)
            )
        }
        Exit::Failure(failure) => {
            let (tag, field, value) = match failure {
                Failure::Fail(error) => ("Fail", "error", error),
                Failure::Die(defect) => ("Die", "defect", defect),
            };
            format!(
                r#"{{"_tag":"Failure","cause":[{{"_tag":"{tag}","{field}":{}}}]}}"#,
                talia_json::stringify(value)
            )
        }
        Exit::Interrupt => format!(
            r#"{{"_tag":"Failure","cause":[{{"_tag":"Interrupt","fiberId":{INTERRUPTOR}}}]}}"#
        ),
    };
    format!(r#"{{"_tag":"Exit","requestId":{id},"exit":{exit}}}"#)
}

/// A `Defect` for the whole connection: the client fails every request it has
/// pending when it reads one.
pub(crate) fn defect(defect: &Value) -> String {
    format!(
        r#"{{"_tag":"Defect","defect":{}}}"#,
        talia_json::stringify(defect)
    )
}
