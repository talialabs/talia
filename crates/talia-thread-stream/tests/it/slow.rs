//! A client that takes long with a chunk, while an agent's large tool outputs are
//! stored by the log itself.

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink, SinkClosed, Streaming as _};
use talia_kernel::testing::env;
use talia_kernel::{EventSink as _, Write};
use talia_log::Log;
use talia_model::{Event, ThreadId};
use talia_thread_stream::shared::{SharedOptions, SharedThreads};
use talia_thread_stream::{CommandOutputHub, ThreadStream};
use tokio::sync::{mpsc, oneshot};

use crate::support::database;

const THREAD: &str = "thread:syn:long-turn";

type Chunk = (Vec<Value>, oneshot::Sender<()>);

/// Like a socket: the next chunk goes out when this one is acknowledged.
struct Acknowledged(mpsc::UnboundedSender<Chunk>);

#[async_trait]
impl RpcSink for Acknowledged {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        let (acknowledge, acknowledged) = oneshot::channel();
        self.0.send((items, acknowledge)).map_err(|_| SinkClosed)?;
        acknowledged.await.map_err(|_| SinkClosed)
    }
}

/// A finished command that printed `bytes`.
fn command(number: usize, bytes: usize) -> anyhow::Result<Event> {
    let at = "2026-01-01T00:00:00.000Z";
    Ok(serde_json::from_value(json!({
        "id": format!("event:slow:{number}"),
        "threadId": THREAD,
        "occurredAt": at,
        "type": "turn-item.updated",
        "payload": {
            "id": format!("item:slow:{number}"), "threadId": THREAD, "runId": null,
            "nodeId": null, "providerThreadId": null, "providerTurnId": null,
            "nativeItemRef": null, "parentItemId": null, "ordinal": 9_000_000 + number,
            "status": "completed", "title": null, "startedAt": at, "completedAt": at,
            "updatedAt": at, "type": "command_execution", "input": "cat a-large-file",
            "output": "x".repeat(bytes), "exitCode": 0,
        },
    }))?)
}

async fn store_one(log: &Log, event: Event) -> anyhow::Result<()> {
    let write = Write {
        events: vec![event],
        ..Write::default()
    };
    log.write(write).await?;
    Ok(())
}

#[tokio::test]
async fn large_tool_outputs_count_as_they_are_sent() -> anyhow::Result<()> {
    let fixture: Value = talia_json::from_str(include_str!("../fixtures/syn_long_turn.json"))?;
    let (_directory, store) = database(&fixture["rows"]).await?;
    let log = Arc::new(Log::new(store.clone(), env()));
    let stream = ThreadStream::new(Arc::new(store), log.clone());
    let input = json!({ "threadId": THREAD, "acceptBoundedSnapshot": true });
    let request = RpcRequest::local("orchestration.subscribeThread", input);
    let (send, mut chunks) = mpsc::unbounded_channel();
    let running = tokio::spawn(async move {
        let mut sink = Acknowledged(send);
        stream.run(request, &mut sink).await
    });
    let (snapshot, acknowledge) = chunks.recv().await.expect("a snapshot");
    assert_eq!(snapshot[0]["kind"], "snapshot");
    acknowledge.send(()).expect("the stream waits");

    // The first is on its way while the others are stored: over 8 MiB of them.
    store_one(&log, command(0, 100)?).await?;
    let (first, held_back) = chunks.recv().await.expect("an event");
    assert_eq!(
        first[0]["event"]["payload"]["id"], "item:slow:0",
        "{first:?}"
    );
    for number in 1..=6 {
        store_one(&log, command(number, 3 * 1024 * 1024)?).await?;
    }
    held_back.send(()).expect("the stream waits");

    let mut ids = BTreeSet::new();
    while ids.len() < 6 {
        let Some((items, acknowledge)) = chunks.recv().await else {
            let ended: Result<(), RpcError> = running.await?;
            anyhow::bail!("the stream ended after {ids:?}: {ended:?}");
        };
        for item in items {
            let payload = &item["event"]["payload"];
            assert_eq!(payload["outputOmitted"], true, "{payload}");
            ids.insert(payload["id"].as_str().expect("an id").to_owned());
        }
        acknowledge.send(()).expect("the stream waits");
    }
    running.abort();
    Ok(())
}

/// The guest of a link has the same limits as the owner: its events are taken
/// as they come, also while it is not asking for the next ones.
#[tokio::test]
async fn a_slow_guest_counts_large_tool_outputs_as_they_are_sent() -> anyhow::Result<()> {
    let fixture: Value = talia_json::from_str(include_str!("../fixtures/syn_long_turn.json"))?;
    let (_directory, store) = database(&fixture["rows"]).await?;
    let log = Arc::new(Log::new(store.clone(), env()));
    let hub = Arc::new(CommandOutputHub::default());
    let guests = SharedThreads::new(Arc::new(store), log.clone(), hub);
    let thread = ThreadId::try_from(THREAD.to_owned())?;
    let mut live = guests.open(&thread, SharedOptions::default()).await?.live;

    store_one(&log, command(0, 100)?).await?;
    let first = live.next().await?.expect("an event");
    assert_eq!(live.encode(first)?.len(), 1);
    // The guest takes long: over 8 MiB of them are stored meanwhile.
    for number in 1..=6 {
        store_one(&log, command(number, 3 * 1024 * 1024)?).await?;
    }
    let mut ids = BTreeSet::new();
    while ids.len() < 6 {
        let events = live.next().await?.expect("the stream goes on");
        for item in live.encode(events)? {
            let id = item["event"]["payload"]["id"].as_str().expect("an id");
            ids.insert(id.to_owned());
        }
    }
    Ok(())
}
