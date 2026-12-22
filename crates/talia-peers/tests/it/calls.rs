//! Calls to an environment that went away without a word, as one that lost
//! power does.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Request;
use axum::response::Response;
use futures_util::StreamExt as _;
use serde_json::{Map, Value, json};
use talia_kernel::LinkedCall;
use talia_model::{ProviderInteractionMode, RuntimeMode};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use crate::support::Side;

/// When Node's `fetch` gives up.
const LIMIT: i64 = 300_000;

/// How the other side answers a call of a tool.
#[derive(Clone, Copy)]
enum Goes {
    BeforeItAnswers,
    /// After the head of the answer and a first piece.
    WhileItAnswers,
}

/// Says it is `descriptor` and begins sessions. Tells of each tool call.
async fn goes_away(descriptor: String, goes: Goes) -> (String, mpsc::UnboundedReceiver<()>) {
    let (called, calls) = mpsc::unbounded_channel();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().fallback(move |request: Request| {
        let (descriptor, called) = (descriptor.clone(), called.clone());
        async move {
            let json = Response::builder().header("content-type", "application/json");
            if request.uri().path() != "/mcp" {
                return json.body(Body::from(descriptor)).unwrap();
            }
            let body = to_bytes(request.into_body(), usize::MAX).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            if body["method"] != "tools/call" {
                let json = json.header("mcp-session-id", "a-session");
                return json.body(Body::from("{}")).unwrap();
            }
            called.send(()).unwrap();
            if matches!(goes, Goes::BeforeItAnswers) {
                std::future::pending::<()>().await;
            }
            let first = Ok::<_, std::convert::Infallible>(Bytes::from_static(b": ping\n\n"));
            let silent = futures_util::stream::iter([first]).chain(futures_util::stream::pending());
            let events = Response::builder().header("content-type", "text/event-stream");
            events.body(Body::from_stream(silent)).unwrap()
        }
    });
    tokio::spawn(async move { axum::serve(listener, router).await });
    (origin, calls)
}

async fn call_of_one_who(goes: Goes) -> String {
    let (a, b) = (Side::start("left").await, Side::start("right").await);
    a.link(&b).await;
    let (origin, mut calls) = goes_away(b.descriptor.to_string(), goes).await;
    let urls = json!([origin]).to_string();
    let moved = a.store.write(move |tx| {
        tx.execute("UPDATE peer_environment_links SET urls_json = ?", [urls])?;
        Ok::<_, talia_store::Error>(())
    });
    moved.await.unwrap();

    let linked = Arc::clone(&a.linked);
    let call = tokio::spawn(async move {
        let call = LinkedCall {
            environment_id: "right-environment".to_owned(),
            tool: "t3_thread_wait".to_owned(),
            arguments: Map::new(),
            runtime_mode: RuntimeMode::FullAccess,
            interaction_mode: ProviderInteractionMode::Default,
            sender: None,
            request_namespace: "namespace".to_owned(),
            follower: None,
        };
        linked.call(call).await
    });
    calls.recv().await.unwrap();
    // A call may wait for minutes.
    a.clock.pass(LIMIT - 1);
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    assert!(!call.is_finished());
    a.clock.pass(1);
    let ends = async {
        while !call.is_finished() {
            // The silence begins anew with the piece, whenever that is read.
            if matches!(goes, Goes::WhileItAnswers) {
                a.clock.pass(LIMIT);
            }
            tokio::task::yield_now().await;
        }
    };
    // Only a failing test waits this long.
    let ended = tokio::time::timeout(Duration::from_secs(10), ends).await;
    ended.expect("the call is still waiting");
    call.await.unwrap().unwrap_err().message
}

#[tokio::test]
async fn a_call_nobody_answers_ends() {
    for goes in [Goes::BeforeItAnswers, Goes::WhileItAnswers] {
        let message = call_of_one_who(goes).await;
        assert!(
            message.contains("The call may still have run there."),
            "{message}"
        );
    }
}
