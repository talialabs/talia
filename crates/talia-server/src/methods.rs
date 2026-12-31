//! Copies the features' methods into the socket's router and keeps a log of
//! the calls nobody could answer. That log is how to find out what a client
//! still misses, so it says each thing once and in one line.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{ClientSession, MethodKind, RpcError, RpcRequest, RpcSink, RpcTable, SinkClosed};
use talia_auth::SessionCheck;
use talia_rpc::{Chunk, Failure, RequestContext, Router, Sink};
use talia_schema::{Schema, schema};
use tokio_util::sync::CancellationToken;

use crate::tracefile::{FAILED, Span, Traces};

/// The target of every line below: `RUST_LOG=methods=debug` shows all calls.
const TARGET: &str = "methods";

#[derive(Default)]
struct Calls {
    /// Methods nobody has built, and how often each was called.
    missing: BTreeMap<String, u64>,
}

/// What clients asked for and did not get.
#[derive(Default)]
pub struct MethodLog(Mutex<Calls>);

impl MethodLog {
    fn called(&self, table: &RpcTable, method: &str) {
        if table.is_built(method) {
            tracing::debug!(target: TARGET, "call     {method}");
            return;
        }
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = calls.missing.entry(method.to_owned()).or_default();
        *count += 1;
        if *count > 1 {
            return;
        }
        let answer = match (table.has_placeholder(method), table.kind(method)) {
            (true, _) => "a placeholder answers",
            (false, Some(MethodKind::Stream)) => "the stream stays silent",
            (false, _) => "the call fails",
        };
        tracing::warn!(target: TARGET, "missing  {method} ({answer})");
    }

    fn failed(table: &RpcTable, method: &str, error: &RpcError) {
        match error {
            RpcError::Interrupted => tracing::debug!(target: TARGET, "ended    {method}"),
            // `called` has said so.
            RpcError::Die(_) if !table.is_built(method) => {}
            RpcError::Die(text) => tracing::error!(target: FAILED, "defect   {method}: {text}"),
            RpcError::Fail(error) => {
                let error = talia_json::stringify(error);
                tracing::warn!(target: FAILED, "failed   {method}: {error}");
            }
        }
    }

    /// One line with every missing method that was called, for the end.
    pub fn summary(&self) -> Option<String> {
        let calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if calls.missing.is_empty() {
            return None;
        }
        let names: Vec<String> = calls
            .missing
            .iter()
            .map(|(method, count)| format!("{method} ×{count}"))
            .collect();
        Some(names.join(", "))
    }
}

fn failure(error: RpcError) -> Failure {
    match error {
        RpcError::Fail(error) => Failure::Fail(error),
        RpcError::Die(text) => Failure::Die(Value::String(text)),
        RpcError::Interrupted => Failure::Interrupt,
    }
}

struct ToClient(Sink);

#[async_trait]
impl RpcSink for ToClient {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        self.0.send(Chunk(items)).await.map_err(|_| SinkClosed)
    }
}

/// What stands before every handler.
struct Bridge {
    table: RpcTable,
    sessions: Arc<dyn SessionCheck>,
    log: Arc<MethodLog>,
    traces: Option<Arc<Traces>>,
}

impl Bridge {
    /// Decodes the payload, then asks whether the session may do this, in
    /// upstream's order. The handler gets the decoded payload: defaults filled
    /// in, unknown keys gone, plain JSON.
    fn admit(
        &self,
        schema: Schema,
        payload: &Value,
        context: &RequestContext,
        cancelled: CancellationToken,
    ) -> Result<RpcRequest, RpcError> {
        let method = context.method();
        // `ws.rs` puts it into every connection's context.
        let session = context
            .get::<Arc<ClientSession>>()
            .cloned()
            .ok_or_else(|| RpcError::Die("The connection has no session".to_owned()))
            .and_then(|session| {
                let sent = payload;
                let mut payload = schema
                    .decode(sent)
                    .map_err(|error| RpcError::Die(error.message()))?;
                keep_added(method, sent, &mut payload);
                self.sessions.authorize(&session, method, &payload)?;
                Ok((session, payload))
            });
        let (session, payload) = session.inspect_err(|error| {
            let error = match error {
                RpcError::Fail(error) => talia_json::stringify(error),
                other => other.to_string(),
            };
            tracing::warn!(target: FAILED, "refused  {method}: {error}");
        })?;
        self.log.called(&self.table, method);
        Ok(RpcRequest {
            method: method.to_owned(),
            payload,
            session,
            cancelled,
        })
    }

    fn ended<T>(
        &self,
        method: &str,
        span: Span,
        result: Result<T, RpcError>,
    ) -> Result<T, Failure> {
        span.end(result.as_ref().err());
        result.map_err(|error| {
            MethodLog::failed(&self.table, method, &error);
            failure(error)
        })
    }
}

/// Fields that talia adds to a payload of upstream's, whose schema drops them.
/// The handler checks them. They are of the payload itself: none is deeper in it yet.
fn keep_added(method: &str, sent: &Value, decoded: &mut Value) {
    let added: &[&str] = match method {
        "projects.mutate" => &["faviconUpload"],
        "projects.writeFile" => &["expected"],
        "agentSessions.importChosen" => &["sessions"],
        "appImport.allowKeys" => &["threadId", "allow"],
        "assets.createUrl" => &["fit"],
        // "Done" of a message (`talia-web`, `user_action.rs`).
        "orchestration.dispatchCommand" => &["doneTaskIds"],
        // Which log a client's place is of (`talia_kernel::LogRuns`), newer than the pin.
        "orchestration.subscribeShell" | "orchestration.subscribeThread" => &["eventLogId"],
        // A tab of the server's own browser (`talia-preview`).
        "preview.open" => &["headless"],
        _ => &[],
    };
    for name in added {
        if let (Some(value), Some(decoded)) = (sent.get(name), decoded.as_object_mut()) {
            decoded.insert((*name).to_owned(), value.clone());
        }
    }
}

/// The method whose payload `method` takes. The pinned upstream has no schema
/// of a method talia adds, which takes what its sibling takes.
fn payload_of(method: &str) -> &str {
    match method {
        "agentSessions.importWithProgress" | "agentSessions.importChosen" => "agentSessions.import",
        "agentSessions.list" | "appImport.allowKeys" => "agentSessions.scan",
        _ => method,
    }
}

/// The router of `table`, or the methods upstream has no payload schema for.
pub fn router(
    table: RpcTable,
    sessions: Arc<dyn SessionCheck>,
    log: Arc<MethodLog>,
    traces: Option<Arc<Traces>>,
) -> Result<Router, Vec<String>> {
    let methods = table.methods();
    let bridge = Arc::new(Bridge {
        table,
        sessions,
        log,
        traces,
    });
    let mut router = Router::new();
    let mut without_schema = Vec::new();
    for (method, kind) in methods {
        let Some(schema) = schema(&format!("rpc:{}:payload", payload_of(&method))) else {
            without_schema.push(method);
            continue;
        };
        let bridge = Arc::clone(&bridge);
        match kind {
            MethodKind::Unary => router.unary(method, move |payload, context| {
                let bridge = Arc::clone(&bridge);
                async move {
                    // The router drops this future when the client goes away.
                    let cancelled = CancellationToken::new();
                    let _cancel = cancelled.clone().drop_guard();
                    let span = Span::start(bridge.traces.as_ref(), context.method());
                    let result = match bridge.admit(schema, &payload, &context, cancelled) {
                        Ok(request) => span.around(bridge.table.call(request)).await,
                        // `admit` has logged it.
                        Err(error) => {
                            span.end(Some(&error));
                            return Err(failure(error));
                        }
                    };
                    bridge.ended(context.method(), span, result)
                }
            }),
            MethodKind::Stream => router.push(method, move |payload, context, sink| {
                let bridge = Arc::clone(&bridge);
                async move {
                    let cancelled = CancellationToken::new();
                    let _cancel = cancelled.clone().drop_guard();
                    let span = Span::start(bridge.traces.as_ref(), context.method());
                    let request = match bridge.admit(schema, &payload, &context, cancelled) {
                        Ok(request) => request,
                        Err(error) => {
                            span.end(Some(&error));
                            return Err(failure(error));
                        }
                    };
                    let mut sink = ToClient(sink);
                    let result = bridge.table.stream(request, &mut sink).await;
                    bridge.ended(context.method(), span, result)
                }
            }),
        }
    }
    if without_schema.is_empty() {
        Ok(router)
    } else {
        Err(without_schema)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Not kept, and why.
    const LOST: &[(&str, &str, &str)] = &[(
        "orchestration.dispatchCommand",
        "$.retryOfRunId",
        "changes what is stored of a message, so its repair is a change of its own",
    )];

    /// The keys of `sent` that `kept` has not.
    fn missing(sent: &Value, kept: &Value, path: &str, found: &mut Vec<String>) {
        match sent {
            Value::Object(fields) => {
                for (name, value) in fields {
                    let path = format!("{path}.{name}");
                    match kept.get(name) {
                        Some(kept) => missing(value, kept, &path, found),
                        None => found.push(path),
                    }
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    missing(item, &kept[index], &format!("{path}[{index}]"), found);
                }
            }
            _ => {}
        }
    }

    /// The examples have every field that talia's app sends beyond upstream's schema: a test of
    /// `native/crates/contract` says which one is not there.
    #[test]
    fn a_field_that_talia_adds_reaches_the_handler() {
        let examples = include_str!("../tests/added_fields.json");
        let examples: Vec<Value> = serde_json::from_str(examples).expect("the examples");
        let mut lost = Vec::new();
        for example in &examples {
            let method = example["method"].as_str().expect("a method");
            let sent = &example["payload"];
            let schema = schema(&format!("rpc:{}:payload", payload_of(method)));
            let schema = schema.expect("a schema");
            let mut decoded = schema.decode(sent).expect("a payload");
            keep_added(method, sent, &mut decoded);
            let mut found = Vec::new();
            missing(sent, &decoded, "$", &mut found);
            lost.extend(found.into_iter().map(|path| (method, path)));
        }
        let lost: Vec<_> = { lost.iter() }
            .map(|(method, path)| (*method, path.as_str()))
            .collect();
        let known: Vec<_> = LOST
            .iter()
            .map(|(method, path, _)| (*method, *path))
            .collect();
        assert_eq!(
            lost, known,
            "a field that is lost belongs into `keep_added`"
        );
    }

    #[test]
    fn what_nobody_knows_is_dropped() {
        let method = "projects.writeFile";
        let sent = json!({ "cwd": "/a", "relativePath": "b", "contents": "c", "expected": "d",
            "other": "e" });
        let schema = schema(&format!("rpc:{method}:payload")).expect("a schema");
        let mut decoded = schema.decode(&sent).expect("a payload");
        keep_added(method, &sent, &mut decoded);
        assert_eq!(decoded.get("other"), None);
    }
}
