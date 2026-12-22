//! `subscribeShell`, against what upstream streams for the same changes.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt as _};
use serde_json::{Value, json};
use talia_app::{App, RpcError, RpcRequest, RpcSink, SinkClosed};
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::testing::FakeSink;
use talia_kernel::{Cause, EventSink as _, Write, cause};
use talia_model::Event;
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::Store;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::fixture::{Filled, load, projects, same, shell_fixture};

const METHOD: &str = "orchestration.subscribeShell";

/// Projects whose changes the test makes.
struct Changing {
    listed: Vec<OrchestrationProjectShell>,
    changes: Mutex<Option<mpsc::UnboundedReceiver<ProjectChange>>>,
    /// Events up to here are deleted while the projects are read.
    meanwhile: Option<(Store, i64)>,
}

#[async_trait]
impl ProjectShells for Changing {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        if let Some((store, through)) = &self.meanwhile {
            let through = *through;
            let write = store.write(move |tx| {
                tx.execute(
                    "INSERT OR REPLACE INTO orchestration_v2_projection_metadata
                      (projection_name, schema_version, last_sequence, updated_at)
                    VALUES ('event-log-pruned-through', 2, ?1, '')",
                    [through],
                )?;
                Ok::<_, talia_store::Error>(())
            });
            write.await.map_err(cause)?;
        }
        Ok(self.listed.clone())
    }

    fn changes(&self, _: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        let mut changes = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        match changes.take() {
            Some(mut changes) => stream::poll_fn(move |cx| changes.poll_recv(cx))
                .map(Ok)
                .boxed(),
            None => stream::pending().boxed(),
        }
    }
}

struct Channel(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Channel {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

/// One client following a database that holds upstream's first rows.
struct Client {
    filled: Filled,
    sink: FakeSink,
    projects: mpsc::UnboundedSender<ProjectChange>,
    items: mpsc::UnboundedReceiver<Value>,
    task: JoinHandle<Result<(), RpcError>>,
}

impl Client {
    /// `log_length` is how many events upstream had already stored.
    async fn subscribe(
        shell: &Value,
        payload: Value,
        log_length: usize,
        any: &Value,
    ) -> Result<Self> {
        Self::subscribe_while(shell, payload, log_length, any, None).await
    }

    /// The log deletes events up to `pruned` while the stream begins.
    async fn subscribe_while(
        shell: &Value,
        payload: Value,
        log_length: usize,
        any: &Value,
        pruned: Option<i64>,
    ) -> Result<Self> {
        let filled = Filled::new(&shell["tables"]).await?;
        let sink = FakeSink::default();
        let any: Event = serde_json::from_value(any.clone())?;
        sink.write(Write {
            events: vec![any; log_length],
            ..Write::default()
        })
        .await?;
        let (projects_send, projects_receive) = mpsc::unbounded_channel();
        let changing = Changing {
            listed: projects(&shell["projects"])?,
            changes: Mutex::new(Some(projects_receive)),
            meanwhile: pruned.map(|through| (filled.store.clone(), through)),
        };
        let app: App = filled.app(&sink, Arc::new(changing))?;
        let (send, items) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let request = RpcRequest::local(METHOD, payload);
            app.rpc.stream(request, &mut Channel(send)).await
        });
        Ok(Self {
            filled,
            sink,
            projects: projects_send,
            items,
            task,
        })
    }

    async fn next(&mut self) -> Result<Value> {
        self.items.recv().await.context("the stream ended")
    }

    /// Writes events and returns what the client is sent for them. A project
    /// removed after them all marks the end, also where nothing is sent.
    async fn write(&mut self, events: Vec<Event>) -> Result<Vec<Value>> {
        self.sink
            .write(Write {
                events,
                ..Write::default()
            })
            .await?;
        self.projects.send(ProjectChange {
            sequence: i64::MAX,
            project_id: "marker".to_owned(),
            project: None,
        })?;
        let mut items = Vec::new();
        loop {
            let item = self.next().await?;
            if item["projectId"] == "marker" {
                return Ok(items);
            }
            items.push(item);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_stream_in_each_form() -> Result<()> {
    let shell = shell_fixture()?;
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/stream.json"))?;
    let batches = fixture["batches"].as_array().context("batches")?;
    for case in fixture["streams"].as_array().context("streams")? {
        let label = format!("deltas {} compact {}", case["deltas"], case["compact"]);
        let expected = case["expected"].as_array().context("items")?;
        let head = expected[0]["snapshot"]["snapshotSequence"]
            .as_u64()
            .context("sequence")?;
        let payload = json!({
            "requestCompletionMarker": true,
            "compactShell": case["compact"],
            "compactIds": case["compact"],
            "acceptShellDeltas": case["deltas"],
        });
        let any = &batches[0]["events"][0];
        let mut client = Client::subscribe(&shell, payload, head.try_into()?, any).await?;
        for theirs in &expected[..2] {
            same(&client.next().await?, theirs, &label);
        }

        let mut rest = &expected[2..];
        for batch in batches {
            let threads = serde_json::from_value(batch["threadIds"].clone())?;
            load(&client.filled.store, &batch["tables"], Some(threads)).await?;
            let events: Vec<Event> = serde_json::from_value(batch["events"].clone())?;
            let last = batch["sequences"].as_array().context("sequences")?;
            let last = last.iter().filter_map(Value::as_i64).max();
            let due = rest.partition_point(|item| item["sequence"].as_i64() <= last);
            let (theirs, later) = rest.split_at(due);
            rest = later;
            let ours = client.write(events).await?;
            same(
                &Value::Array(ours),
                &Value::Array(theirs.to_vec()),
                &format!("{label}, up to {last:?}"),
            );
        }
        assert!(rest.is_empty(), "{label}: {rest:?}");
        client.task.abort();
    }
    Ok(())
}

/// What a client gets when it comes back with the sequence it had.
#[tokio::test(start_paused = true)]
async fn resuming_from_a_cursor() -> Result<()> {
    let shell = shell_fixture()?;
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/stream.json"))?;
    let any = &fixture["batches"][0]["events"][0];
    let head = fixture["streams"][0]["expected"][0]["snapshot"]["snapshotSequence"]
        .as_u64()
        .context("sequence")?;
    let length = usize::try_from(head)?;

    let payload = json!({ "afterSequence": head, "requestCompletionMarker": true });
    let mut client = Client::subscribe(&shell, payload, length, any).await?;
    let marker = client.next().await?;
    assert_eq!(
        marker,
        json!({ "kind": "synchronized", "throughSequence": head })
    );

    // Two events back: the rows of their threads, then the marker.
    let payload = json!({ "afterSequence": head - 2, "requestCompletionMarker": true });
    let mut client = Client::subscribe(&shell, payload, length, any).await?;
    let first = client.next().await?;
    assert_eq!(first["kind"], "thread.updated", "{first}");
    assert_eq!(first["sequence"], head, "{first}");
    assert_eq!(client.next().await?["kind"], "synchronized");

    // Events after the cursor may be deleted: no part of what it missed.
    let mut pruned = shell.clone();
    let tables = pruned["tables"].as_array_mut().context("tables")?;
    tables.push(json!({
        "table": "orchestration_v2_projection_metadata",
        "columns": ["projection_name", "schema_version", "last_sequence", "updated_at"],
        "rows": [["event-log-pruned-through", 2, head - 1, "2026-12-01T00:00:00.000Z"]],
    }));
    for (after, fallback, kind) in [
        (head - 2, false, "snapshot"),
        (head - 2, true, "snapshot-required"),
        (head - 1, false, "thread.updated"),
        (head, false, "synchronized"),
    ] {
        let mut payload = json!({ "afterSequence": after, "requestCompletionMarker": true });
        if fallback {
            payload["httpSnapshotFallback"] = json!(true);
        }
        let mut client = Client::subscribe(&pruned, payload, length, any).await?;
        assert_eq!(client.next().await?["kind"], kind, "after {after}");
    }

    // The same when they are deleted while it is being answered.
    for (through, kind) in [(head - 1, "snapshot"), (head - 2, "thread.updated")] {
        let payload = json!({ "afterSequence": head - 2, "requestCompletionMarker": true });
        let through = Some(i64::try_from(through)?);
        let client = Client::subscribe_while(&shell, payload, length, any, through);
        let first = client.await?.next().await?;
        assert_eq!(first["kind"], kind, "{through:?}: {first}");
    }

    // A cursor this log never had.
    let payload = json!({ "afterSequence": head + 1, "httpSnapshotFallback": true });
    let mut client = Client::subscribe(&shell, payload, length, any).await?;
    assert_eq!(client.next().await?, json!({ "kind": "snapshot-required" }));
    assert!(client.items.recv().await.is_none());
    client.task.await??;

    let payload = json!({ "afterSequence": head + 1 });
    let mut client = Client::subscribe(&shell, payload, length, any).await?;
    assert_eq!(client.next().await?["kind"], "snapshot");
    Ok(())
}
