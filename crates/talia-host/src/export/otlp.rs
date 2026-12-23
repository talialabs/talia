//! The OTLP JSON of what talia exports, shaped as effect's `OtlpTracer.js`
//! and `OtlpResource.js` shape it. Only what the trace file holds goes out: it
//! is already without secrets.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

/// `OtlpResource.unknownToAttributeValue`.
pub(crate) fn any_value(value: &Value) -> Value {
    match value {
        Value::String(text) => json!({"stringValue": text}),
        Value::Bool(flag) => json!({"boolValue": flag}),
        Value::Number(number) if number.is_i64() || number.is_u64() => json!({"intValue": number}),
        Value::Number(number) => json!({"doubleValue": number}),
        Value::Array(items) => {
            json!({"arrayValue": {"values": items.iter().map(any_value).collect::<Vec<_>>()}})
        }
        other => json!({"stringValue": talia_json::stringify(other)}),
    }
}

fn attribute(key: &str, value: &Value) -> Value {
    json!({"key": key, "value": any_value(value)})
}

pub(crate) fn attributes(of: &Map<String, Value>) -> Vec<Value> {
    of.iter()
        .map(|(key, value)| attribute(key, value))
        .collect()
}

/// Who is sending (`config.ts`, `otlpResource`).
pub(crate) struct Sender<'a> {
    pub version: &'a str,
    pub channel: &'a str,
    pub instance: &'a str,
    pub host: &'a str,
    /// `OTEL_RESOURCE_ATTRIBUTES`.
    pub operator: &'a BTreeMap<String, String>,
}

pub(crate) fn resource(sender: &Sender<'_>) -> Value {
    let operator = |name: &str, own: &str| {
        let value = sender.operator.get(name).filter(|value| !value.is_empty());
        value.map_or(own, String::as_str).to_owned()
    };
    let environment = match sender.channel {
        "dev" => "development",
        "preview" => "staging",
        _ => "production",
    };
    let mut all = Map::new();
    for (name, value) in [
        ("telemetry.sdk.name", "talia"),
        ("telemetry.sdk.language", "rust"),
        ("telemetry.sdk.version", sender.version),
    ] {
        all.insert(name.to_owned(), json!(value));
    }
    for (name, value) in sender.operator {
        all.insert(name.clone(), json!(value));
    }
    let own = [
        ("service.namespace", "t3code".to_owned()),
        ("service.runtime", "t3-server".to_owned()),
        ("t3code.server.managed_by", "standalone".to_owned()),
        (
            "service.instance.id",
            operator("service.instance.id", sender.instance),
        ),
        (
            "t3code.release.channel",
            operator("t3code.release.channel", sender.channel),
        ),
        (
            "deployment.environment.name",
            operator("deployment.environment.name", environment),
        ),
        ("host.name", operator("host.name", sender.host)),
        ("process.runtime.name", "rust".to_owned()),
    ];
    for (name, value) in own {
        all.insert(name.to_owned(), json!(value));
    }
    all.shift_remove("service.name");
    all.shift_remove("service.version");
    all.insert("service.name".to_owned(), json!("t3code-server"));
    all.insert("service.version".to_owned(), json!(sender.version));
    json!({"attributes": attributes(&all), "droppedAttributesCount": 0})
}

/// The name and message of the error a recorded cause starts with.
fn error_of(cause: &str) -> (&str, &str) {
    let first = cause.lines().next().unwrap_or_default();
    match first.split_once(": ") {
        Some((name, message)) if !name.is_empty() && !name.contains(' ') => (name, message),
        _ => ("Error", first),
    }
}

/// A span of a record of the trace file.
pub(crate) fn span(record: &Value) -> Value {
    let empty = Map::new();
    let object = |value: &'_ Value| value.as_object().cloned().unwrap_or_default();
    let mut own = attributes(record["attributes"].as_object().unwrap_or(&empty));
    let mut events: Vec<Value> = record["events"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|event| {
            json!({
                "name": event["name"],
                "timeUnixNano": event["timeUnixNano"],
                "attributes": attributes(&object(&event["attributes"])),
                "droppedAttributesCount": 0,
            })
        })
        .collect();
    let exit = &record["exit"];
    let status = match exit["_tag"].as_str() {
        Some("Failure") => {
            let cause = exit["cause"].as_str().unwrap_or_default();
            let (name, message) = error_of(cause);
            let detail = [
                ("exception.type", name),
                ("exception.message", message),
                ("exception.stacktrace", cause),
            ];
            events.push(json!({
                "name": "exception",
                "timeUnixNano": record["endTimeUnixNano"],
                "droppedAttributesCount": 0,
                "attributes": detail.map(|(key, value)| attribute(key, &json!(value))),
            }));
            json!({"code": 2, "message": message})
        }
        Some("Interrupted") => {
            own.push(attribute("effect.fiber.interrupted", &json!(true)));
            json!({"code": 0})
        }
        _ => json!({"code": 0}),
    };
    let kind = match record["kind"].as_str() {
        Some("server") => 2,
        Some("client") => 3,
        Some("producer") => 4,
        Some("consumer") => 5,
        _ => 1,
    };
    let mut span = Map::new();
    span.insert("traceId".to_owned(), record["traceId"].clone());
    span.insert("spanId".to_owned(), record["spanId"].clone());
    if let Some(parent) = record.get("parentSpanId") {
        span.insert("parentSpanId".to_owned(), parent.clone());
    }
    for (name, value) in [
        ("name", record["name"].clone()),
        ("kind", json!(kind)),
        ("startTimeUnixNano", record["startTimeUnixNano"].clone()),
        ("endTimeUnixNano", record["endTimeUnixNano"].clone()),
        ("attributes", Value::Array(own)),
        ("droppedAttributesCount", json!(0)),
        ("events", Value::Array(events)),
        ("droppedEventsCount", json!(0)),
        ("status", status),
        ("links", json!([])),
        ("droppedLinksCount", json!(0)),
    ] {
        span.insert(name.to_owned(), value);
    }
    Value::Object(span)
}

/// One request's body.
pub(crate) fn traces(resource: &Value, version: &str, spans: &[Value]) -> Value {
    json!({"resourceSpans": [{
        "resource": resource,
        "scopeSpans": [{"scope": {"name": "talia", "version": version}, "spans": spans}],
    }]})
}

pub(crate) fn logs(resource: &Value, version: &str, records: &[Value]) -> Value {
    json!({"resourceLogs": [{
        "resource": resource,
        "scopeLogs": [{"scope": {"name": "talia", "version": version}, "logRecords": records}],
    }]})
}

pub(crate) fn metrics(resource: &Value, metrics: &[Value]) -> Value {
    json!({"resourceMetrics": [{
        "resource": resource,
        "scopeMetrics": [{"scope": {"name": "t3code-server"}, "metrics": metrics}],
    }]})
}
