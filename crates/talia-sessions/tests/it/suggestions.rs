//! `orchestration.subscribePromptSuggestion`: what agents predict their person
//! says next, per thread.

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink, SinkClosed, Streaming};
use talia_provider::AdapterEvent;
use tokio::sync::mpsc;

use crate::support::{World, event, id, thread};
use talia_kernel::ReleaseReason::ManualShutdown;

struct Sink(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Sink {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

struct Watching {
    items: mpsc::UnboundedReceiver<Value>,
    request: RpcRequest,
    stream: tokio::task::JoinHandle<Result<(), RpcError>>,
}

fn watch(world: &World, thread: &str) -> Watching {
    let stream = world.manager.prompt_suggestions();
    let request = RpcRequest::local(
        "orchestration.subscribePromptSuggestion",
        json!({ "threadId": thread }),
    );
    let (send, items) = mpsc::unbounded_channel();
    let running = request.clone();
    let stream = tokio::spawn(async move { stream.run(running, &mut Sink(send)).await });
    Watching {
        items,
        request,
        stream,
    }
}

fn suggested(thread: &str, run: &str, text: &str) -> AdapterEvent {
    AdapterEvent::PromptSuggestion {
        thread: id(thread),
        run: id(run),
        text: text.to_owned(),
    }
}

fn shown(run: &str, text: &str) -> Value {
    json!({ "runId": run, "text": text })
}

#[tokio::test]
async fn a_thread_is_offered_its_latest_suggestion() {
    let world = World::new();
    world.open("thread:1", "session:1").await;
    let agent = world.agent(0);
    let mut first = watch(&world, "thread:1");
    assert_eq!(first.items.recv().await.unwrap(), Value::Null);

    agent
        .emit(suggested("thread:2", "run:9", "Not yours"))
        .await;
    agent
        .emit(suggested("thread:1", "run:1", "Run the tests"))
        .await;
    let offered = first.items.recv().await.unwrap();
    assert_eq!(offered, shown("run:1", "Run the tests"));
    // Past the session that said it, and for whoever looks later.
    world.release("session:1", ManualShutdown).await;
    let mut later = watch(&world, "thread:1");
    assert_eq!(later.items.recv().await.unwrap(), offered);

    world.open("thread:1", "session:1").await;
    let agent = world.agent(1);
    agent
        .emit(suggested("thread:1", "run:2", "Now ship it"))
        .await;
    let next = first.items.recv().await.unwrap();
    assert_eq!(next, shown("run:2", "Now ship it"));
    // An empty text takes it back.
    agent.emit(suggested("thread:1", "run:2", "")).await;
    assert_eq!(first.items.recv().await.unwrap(), Value::Null);

    first.request.cancelled.cancel();
    first.stream.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_thread_that_is_gone_is_offered_nothing() {
    let world = World::new();
    world.open("thread:1", "session:1").await;
    let mut deleted = thread("thread:2");
    deleted.deleted_at = Some("2026-01-02T03:04:05.000Z".parse().unwrap());
    world
        .store
        .seed(event("thread:2", "thread.deleted", &deleted));
    let mut unknown = watch(&world, "thread:none");
    let mut gone = watch(&world, "thread:2");
    assert_eq!(unknown.items.recv().await.unwrap(), Value::Null);
    assert_eq!(gone.items.recv().await.unwrap(), Value::Null);
    let agent = world.agent(0);
    agent.emit(suggested("thread:2", "run:1", "Old")).await;
    agent.emit(suggested("thread:none", "run:1", "Old")).await;
    world.settle().await;
    assert!(unknown.items.try_recv().is_err());
    assert!(gone.items.try_recv().is_err());
}
