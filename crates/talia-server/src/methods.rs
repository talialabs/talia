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
use tokio_util::sync::CancellationToken;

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
            RpcError::Die(text) => tracing::error!(target: TARGET, "defect   {method}: {text}"),
            RpcError::Fail(error) => {
                let error = talia_json::stringify(error);
                tracing::warn!(target: TARGET, "failed   {method}: {error}");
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

/// `ws.rs` puts the session into every connection's context.
fn session(context: &RequestContext) -> Result<Arc<ClientSession>, RpcError> {
    context
        .get::<Arc<ClientSession>>()
        .cloned()
        .ok_or_else(|| RpcError::Die("The connection has no session".to_owned()))
}

fn request(
    payload: Value,
    context: &RequestContext,
    cancelled: CancellationToken,
) -> Result<RpcRequest, RpcError> {
    Ok(RpcRequest {
        method: context.method().to_owned(),
        payload,
        session: session(context)?,
        cancelled,
    })
}

pub fn router(table: RpcTable, sessions: Arc<dyn SessionCheck>, log: Arc<MethodLog>) -> Router {
    let table = Arc::new(table);
    let mut router = Router::new();

    router.guard({
        let table = Arc::clone(&table);
        move |context, payload| {
            session(context)
                .and_then(|session| sessions.authorize(&session, context.method(), payload))
                .map_err(|error| {
                    MethodLog::failed(&table, context.method(), &error);
                    failure(error)
                })
        }
    });

    for (method, kind) in table.methods() {
        let (table, log) = (Arc::clone(&table), Arc::clone(&log));
        match kind {
            MethodKind::Unary => router.unary(method, move |payload, context| {
                let (table, log) = (Arc::clone(&table), Arc::clone(&log));
                async move {
                    // The router drops this future when the client goes away.
                    let cancelled = CancellationToken::new();
                    let _cancel = cancelled.clone().drop_guard();
                    log.called(&table, context.method());
                    let answer = match request(payload, &context, cancelled) {
                        Ok(request) => table.call(request).await,
                        Err(error) => Err(error),
                    };
                    answer.map_err(|error| {
                        MethodLog::failed(&table, context.method(), &error);
                        failure(error)
                    })
                }
            }),
            MethodKind::Stream => router.push(method, move |payload, context, sink| {
                let (table, log) = (Arc::clone(&table), Arc::clone(&log));
                async move {
                    let cancelled = CancellationToken::new();
                    let _cancel = cancelled.clone().drop_guard();
                    log.called(&table, context.method());
                    let end = match request(payload, &context, cancelled) {
                        Ok(request) => table.stream(request, &mut ToClient(sink)).await,
                        Err(error) => Err(error),
                    };
                    end.map_err(|error| {
                        MethodLog::failed(&table, context.method(), &error);
                        failure(error)
                    })
                }
            }),
        }
    }
    router
}
