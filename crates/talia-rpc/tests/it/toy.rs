//! The methods of `../interop/toy.mjs`, so that what upstream answered to
//! them is what this crate must answer.

use std::convert::identity;
use std::sync::Arc;

use futures_util::stream::{self, BoxStream, StreamExt};
use serde_json::{Map, Value, json};
use talia_rpc::{Chunk, Failure, Router};
use tokio::sync::Notify;

/// What `test.revoke` rings, kept in the connection's context.
#[derive(Debug, Clone, Default)]
pub struct Revoke(pub Arc<Notify>);

/// The counting streams, registered in both of the ways a stream can be, so
/// that the recordings check each.
const PULLED: [&str; 3] = [
    "test.count",
    "orchestration.subscribeShell",
    "terminal.attach",
];
const PUSHED: [&str; 3] = [
    "subscribeServerConfig",
    "orchestration.subscribeThread",
    "terminal.observe",
];

/// `payload?.key ?? null`.
fn field(payload: &Value, key: &str) -> Value {
    payload.get(key).cloned().unwrap_or(Value::Null)
}

fn message(payload: &Value) -> String {
    payload
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("boom")
        .to_owned()
}

fn chunk(values: &Value) -> Result<Chunk, Failure> {
    Ok(Chunk(
        values.as_array().into_iter().flatten().cloned().collect(),
    ))
}

fn counting(payload: &Value) -> BoxStream<'static, Result<Chunk, Failure>> {
    if let Some(items) = payload.get("items").and_then(Value::as_array) {
        let chunks: Vec<_> = items.iter().map(|item| Ok(item.clone().into())).collect();
        return stream::iter(chunks).boxed();
    }
    if let Some(chunks) = payload.get("chunks").and_then(Value::as_array) {
        let chunks: Vec<_> = chunks.iter().map(chunk).collect();
        return stream::iter(chunks).boxed();
    }
    let count = payload.get("count").and_then(Value::as_u64).unwrap_or(0);
    let size = payload.get("size").and_then(Value::as_u64).unwrap_or(1);
    let size = usize::try_from(size).unwrap_or(1);
    let items = stream::iter(0..count).map(move |index| {
        // `padEnd`; `format!` stops at a width of 65535.
        let mut data = index.to_string();
        data.extend(std::iter::repeat_n('x', size.saturating_sub(data.len())));
        Ok(Chunk::from(json!({
            "type": "output",
            "threadId": "thread-1",
            "terminalId": "default",
            "data": data,
        })))
    });
    let then = payload.get("then").and_then(Value::as_str);
    match then {
        Some("fail") => {
            let error = field(payload, "error");
            items
                .chain(stream::iter([Err(Failure::Fail(error))]))
                .boxed()
        }
        Some("die") => {
            let defect = field(payload, "defect");
            items
                .chain(stream::iter([Err(Failure::Die(defect))]))
                .boxed()
        }
        Some("never") => items.chain(stream::pending()).boxed(),
        _ => items.boxed(),
    }
}

pub fn router() -> Router {
    let mut router = Router::new();
    register(&mut router);
    router
}

pub fn register(router: &mut Router) {
    router.unary("test.echo", |payload, request| async move {
        let headers: Map<String, Value> = payload
            .get("headerNames")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|name| (name.to_owned(), json!(request.header(name))))
            .collect();
        Ok(json!({ "payload": field(&payload, "value"), "headers": headers }))
    });
    router.unary("test.void", |_, _| async { Ok(Value::Null) });
    router.unary("test.fail", |payload, _| async move {
        Err(Failure::Fail(field(&payload, "error")))
    });
    router.unary("test.die", |payload, _| async move {
        Err(Failure::Die(field(&payload, "defect")))
    });
    router.unary("test.dieError", |payload, _| async move {
        Err(Failure::error(message(&payload)))
    });
    router.unary("test.throw", |payload, _| async move {
        // A panic, as a thrown `Error` is in JavaScript.
        assert!(identity(false), "{}", message(&payload));
        Ok(Value::Null)
    });
    router.unary("test.never", |_, _| std::future::pending());
    router.unary("test.revoke", |_, request| async move {
        if let Some(Revoke(revoke)) = request.get() {
            revoke.notify_one();
        }
        Ok(Value::Null)
    });
    router.stream("test.chunks", |payload, _| async move {
        let chunks = field(&payload, "chunks");
        let chunks: Vec<_> = chunks.as_array().into_iter().flatten().map(chunk).collect();
        Ok(stream::iter(chunks))
    });
    for method in PULLED {
        router.stream(method, |payload, _| async move { Ok(counting(&payload)) });
    }
    for method in PUSHED {
        router.push(method, |payload, _, mut sink| async move {
            let mut chunks = counting(&payload);
            while let Some(chunk) = chunks.next().await {
                sink.send(chunk?).await?;
            }
            Ok(())
        });
    }
}
