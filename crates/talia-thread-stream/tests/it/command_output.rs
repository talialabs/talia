//! `subscribeCommandOutput`, the hub behind it and the live output of a read,
//! step by step against what upstream's own hub does
//! (`upstream/make-command-output-fixtures.mjs`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink, SinkClosed, Streaming as _};
use talia_kernel::testing::FakeSink;
use talia_kernel::{CommandOutput as _, EventSink as _, Write};
use talia_model::{ThreadId, TurnItem, TurnItemId};
use talia_store::Store;
use talia_thread_stream::{CommandOutputHub, SubscribeCommandOutput};
use tokio::sync::mpsc;

use crate::support::{database, difference, kept};

const THREAD: &str = "thread:output";

/// What one viewer is sent, as it comes.
struct Channel(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Channel {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for mut frame in items {
            if let Some(text) = frame["text"].as_str() {
                frame["text"] = kept(text);
            }
            self.0.send(frame).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

struct Scenario {
    store: Arc<Store>,
    sink: FakeSink,
    hub: Arc<CommandOutputHub>,
    handler: Arc<SubscribeCommandOutput>,
    viewers: Vec<(String, mpsc::UnboundedReceiver<Value>)>,
}

fn repeated(parts: &Value) -> String {
    let parts = parts.as_array().into_iter().flatten();
    parts
        .map(|part| {
            let times = usize::try_from(part[1].as_u64().unwrap_or_default()).unwrap_or_default();
            part[0].as_str().unwrap_or_default().repeat(times)
        })
        .collect()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

impl Scenario {
    async fn put(&self, step: &Value) -> anyhow::Result<()> {
        let mut item = step["item"].clone();
        if step.get("output").is_some() {
            item["output"] = repeated(&step["output"]).into();
        }
        let row = item.clone();
        self.store
            .write(move |tx| {
                tx.execute(
                    "INSERT OR REPLACE INTO orchestration_v2_projection_turn_items
                     (turn_item_id, thread_id, ordinal, type, status, updated_at, payload_json)
                     VALUES (?, ?, 1, ?, ?, ?, ?)",
                    [
                        text(&row["id"]),
                        text(&row["threadId"]),
                        text(&row["type"]),
                        text(&row["status"]),
                        text(&row["updatedAt"]),
                        &row.to_string(),
                    ],
                )?;
                Ok::<_, talia_store::Error>(())
            })
            .await?;
        if step["step"] == "update" {
            let event = serde_json::from_value(json!({
                "id": "event:update",
                "threadId": THREAD,
                "occurredAt": item["updatedAt"],
                "type": "turn-item.updated",
                "payload": item,
            }))?;
            let write = Write {
                events: vec![event],
                ..Write::default()
            };
            self.sink.write(write).await?;
        }
        Ok(())
    }

    fn subscribe(&mut self, viewer: &str, item: &str) {
        let (send, receive) = mpsc::unbounded_channel();
        self.viewers.push((viewer.to_owned(), receive));
        let handler = Arc::clone(&self.handler);
        let input = json!({ "threadId": THREAD, "itemId": item });
        let request = RpcRequest::local("orchestration.subscribeCommandOutput", input);
        tokio::spawn(async move {
            let mut out = Channel(send.clone());
            let ended = match handler.run(request, &mut out).await {
                Ok(()) => json!("end"),
                Err(RpcError::Fail(error)) => json!({ "error": error }),
                Err(other) => json!(other.to_string()),
            };
            // The test may be over.
            let _ = send.send(ended);
        });
    }

    async fn output(&self, item: &str) -> anyhow::Result<Value> {
        let id = TurnItemId::try_from(item.to_owned())?;
        let thread = ThreadId::try_from(THREAD.to_owned())?;
        let row = self
            .store
            .read(move |conn| {
                Ok::<_, talia_timeline::Error>(talia_timeline::turn_item(conn, &thread, &id)?)
            })
            .await?;
        let shown = row.map(|row| self.hub.live_output(row));
        Ok(match shown {
            Some(TurnItem::CommandExecution(command)) => command
                .output
                .flatten()
                .map_or(Value::Null, |output| kept(&output)),
            _ => Value::Null,
        })
    }

    /// Takes as many frames as upstream sent, and then nothing more may come.
    async fn frames(&mut self, expected: &Value) -> anyhow::Result<Value> {
        let mut seen = serde_json::Map::new();
        for (name, receive) in &mut self.viewers {
            let count = expected[name.as_str()].as_array().map_or(0, Vec::len);
            for _ in 0..count {
                // No timer here: a paused clock would run ahead of the store.
                let frame = receive.recv().await;
                let frame = frame.ok_or_else(|| anyhow::anyhow!("{name} is gone"))?;
                let frames = seen.entry(name.clone()).or_insert_with(|| json!([]));
                if let Some(frames) = frames.as_array_mut() {
                    frames.push(frame);
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        for (name, receive) in &mut self.viewers {
            while let Ok(frame) = receive.try_recv() {
                let frames = seen.entry(name.clone()).or_insert_with(|| json!([]));
                if let Some(frames) = frames.as_array_mut() {
                    frames.push(frame);
                }
            }
        }
        Ok(Value::Object(seen))
    }
}

async fn check(scenario: &Value) -> anyhow::Result<Vec<String>> {
    let (_directory, store) = database(&json!({})).await?;
    let store = Arc::new(store);
    let sink = FakeSink::default();
    let hub = Arc::new(CommandOutputHub::default());
    let handler =
        SubscribeCommandOutput::new(Arc::clone(&store), Arc::new(sink.clone()), Arc::clone(&hub));
    let mut run = Scenario {
        store,
        sink,
        hub,
        handler: Arc::new(handler),
        viewers: Vec::new(),
    };
    let thread = ThreadId::try_from(THREAD.to_owned())?;
    let mut failures = Vec::new();
    let steps = scenario["steps"].as_array().cloned().unwrap_or_default();
    for (number, step) in steps.iter().enumerate() {
        let item = text(&step["id"]);
        let mut output = None;
        match text(&step["step"]) {
            "put" | "update" => run.put(step).await?,
            "append" => {
                let replace = step["replace"].as_bool().unwrap_or(false);
                let id = TurnItemId::try_from(item.to_owned())?;
                run.hub
                    .append(&thread, &id, &repeated(&step["chunk"]), replace);
            }
            "finish" => {
                let id = TurnItemId::try_from(item.to_owned())?;
                run.hub.finish(&thread, &id);
            }
            "subscribe" => run.subscribe(text(&step["viewer"]), item),
            "read" => output = Some(run.output(item).await?),
            other => anyhow::bail!("unknown step {other}"),
        }
        let seen = if step["step"] == "put" {
            json!({})
        } else {
            run.frames(&step["frames"]).await?
        };
        let name = format!("{} step {number}", text(&scenario["name"]));
        if let Some(found) = difference(&step["frames"], &seen, "frames") {
            failures.push(format!("{name}: {found}"));
            break;
        }
        if let Some(output) = output
            && output != step["output"]
        {
            failures.push(format!(
                "{name}: output {output}, expected {}",
                step["output"]
            ));
        }
    }
    Ok(failures)
}

#[tokio::test(start_paused = true)]
async fn the_hub_does_what_upstreams_does() -> anyhow::Result<()> {
    let recorded = include_str!("../command_output/scenarios.json");
    let scenarios: Vec<Value> = talia_json::from_str(recorded)?;
    let mut failures = Vec::new();
    for scenario in &scenarios {
        failures.extend(check(scenario).await?);
    }
    assert!(scenarios.len() > 10);
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    Ok(())
}
