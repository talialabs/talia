//! `orchestration.subscribeCommandOutput`: the first frame, then frames as the
//! command prints, until its row settles.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{FutureExt as _, StreamExt as _};
use serde::Deserialize;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts::OrchestrationV2TurnItemCommandExecution as Command;
use talia_kernel::{EventFilter, EventSink, EventStream, SinkError, Subscription};
use talia_model::{EventBody, StoredEvent, ThreadId, TurnItem, TurnItemId};
use talia_rules::WorkStatus as _;
use talia_store::Store;
use tokio::time::Instant;

use super::{CommandOutputHub, Next, View, stored};

/// The fastest a viewer receives frames while output flows.
const FRAME_INTERVAL: Duration = Duration::from_millis(100);
/// After a viewer fell behind and was sent the whole tail, it waits this long.
const REPLACE_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    thread_id: ThreadId,
    item_id: TurnItemId,
}

fn failure(thread_id: &ThreadId, message: &str) -> RpcError {
    RpcError::Fail(json!({
        "_tag": "OrchestrationV2CommandOutputError",
        "threadId": thread_id.as_str(),
        "message": message,
    }))
}

/// What the stored row has said, from the read and from its later updates.
/// They are what settles a command; agents that report output only as whole
/// snapshots stream through them too.
#[derive(Default)]
struct Row {
    snapshot: Option<String>,
    settled: Option<Box<Command>>,
}

impl Row {
    /// Whether there is something new to send.
    fn observe(&mut self, item: &TurnItem) -> bool {
        let TurnItem::CommandExecution(command) = item else {
            return false;
        };
        let output = command.output.as_ref().and_then(Option::as_deref);
        if !command.status.is_work_active() {
            self.settled = Some(command.clone());
        } else if let Some(output) = output
            && self.snapshot.as_deref() != Some(output)
        {
            self.snapshot = Some(output.to_owned());
        } else {
            return false;
        }
        true
    }
}

/// The updates of one thread's rows, watched for one of them.
struct Updates {
    events: EventStream,
    item_id: TurnItemId,
    /// The stream failed, so the row could never settle.
    lost: bool,
}

impl Updates {
    fn take(&mut self, next: Option<Result<Arc<StoredEvent>, SinkError>>, row: &mut Row) -> bool {
        match next {
            Some(Ok(stored)) => match &stored.event.draft.body {
                EventBody::TurnItemUpdated(item) => {
                    let id = match &**item {
                        TurnItem::CommandExecution(command) => Some(&command.id),
                        _ => None,
                    };
                    id == Some(&self.item_id) && row.observe(item)
                }
                _ => false,
            },
            Some(Err(_)) | None => {
                self.lost = true;
                true
            }
        }
    }
}

/// The handler of `orchestration.subscribeCommandOutput`.
pub struct SubscribeCommandOutput {
    pub(crate) store: Need<Store>,
    pub(crate) sink: Need<dyn EventSink>,
    pub(crate) hub: Arc<CommandOutputHub>,
}

impl SubscribeCommandOutput {
    /// The service a test or another crate builds directly.
    pub fn new(store: Arc<Store>, sink: Arc<dyn EventSink>, hub: Arc<CommandOutputHub>) -> Self {
        Self {
            store: Need::ready(store),
            sink: Need::ready(sink),
            hub,
        }
    }

    async fn serve(&self, input: Input, out: &mut dyn RpcSink) -> Result<(), RpcError> {
        let Input { thread_id, item_id } = input;
        // Before the read, so that nothing printed in between is lost.
        let view = self.hub.view((thread_id.clone(), item_id.clone()));
        let unreadable = || failure(&thread_id, "Failed to read command output.");
        let after = self
            .sink
            .get()
            .latest_sequence(Some(&thread_id))
            .await
            .map_err(|_| unreadable())?;
        let mut updates = Updates {
            events: self.sink.get().subscribe(Subscription {
                thread_id: Some(thread_id.clone()),
                after_sequence: after,
                through_sequence: None,
                kind: Some("turn-item.updated"),
                filter: EventFilter::All,
                bounded: true,
            }),
            item_id: item_id.clone(),
            lost: false,
        };
        let (thread, id) = (thread_id.clone(), item_id);
        let item = self
            .store
            .get()
            .read(move |conn| {
                Ok::<_, crate::StreamError>(talia_timeline::turn_item(conn, &thread, &id)?)
            })
            .await
            .map_err(|_| unreadable())?;
        // Other rows would hold the subscription open forever.
        let Some(item @ TurnItem::CommandExecution(_)) = item else {
            return Err(failure(&thread_id, "No such command."));
        };
        let mut row = Row::default();
        if row.observe(&item) {
            view.changed();
        }
        view.wake.notify_one();
        frames(&view, &mut updates, row, &thread_id, out).await
    }
}

async fn frames(
    view: &View,
    updates: &mut Updates,
    mut row: Row,
    thread_id: &ThreadId,
    out: &mut dyn RpcSink,
) -> Result<(), RpcError> {
    let mut last_frame: Option<Instant> = None;
    let mut throttle = FRAME_INTERVAL;
    loop {
        loop {
            tokio::select! {
                biased;
                () = view.wake.notified() => break,
                next = updates.events.next(), if !updates.lost => {
                    if updates.take(next, &mut row) {
                        view.changed();
                    }
                }
            }
        }
        if !updates.lost
            && let Some(last) = last_frame
        {
            tokio::time::sleep_until(last + throttle).await;
        }
        // A stream of output must not hide that the row settled.
        while !updates.lost
            && let Some(next) = updates.events.next().now_or_never()
        {
            if updates.take(next, &mut row) {
                view.changed();
            }
        }
        if updates.lost {
            return Err(failure(thread_id, "Lost the thread's event stream."));
        }
        last_frame = Some(Instant::now());
        throttle = FRAME_INTERVAL;
        let frame = match &row.settled {
            Some(command) => view.settled(stored::shown(command).as_deref()),
            None => match view.running(row.snapshot.as_deref()) {
                Next::Frame(frame) => frame,
                Next::CaughtUp(frame) => {
                    throttle = REPLACE_INTERVAL;
                    frame
                }
            },
        };
        if frame.kind == "append" && frame.text.is_empty() {
            continue;
        }
        let running = frame.running;
        let value: Value =
            serde_json::to_value(&frame).map_err(|error| RpcError::Die(error.to_string()))?;
        out.send(vec![value]).await?;
        if !running {
            return Ok(());
        }
    }
}

#[async_trait]
impl Streaming for SubscribeCommandOutput {
    async fn run(&self, request: RpcRequest, out: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input: Input = serde_json::from_value(request.payload)
            .map_err(|error| RpcError::Die(error.to_string()))?;
        tokio::select! {
            () = request.cancelled.cancelled() => Err(RpcError::Interrupted),
            served = Box::pin(self.serve(input, out)) => served,
        }
    }
}
