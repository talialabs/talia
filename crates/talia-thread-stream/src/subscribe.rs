//! `orchestration.subscribeThread`: a snapshot or a replay, `synchronized`,
//! then the thread's events as they are stored.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{FutureExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, RpcSink, Streaming, Want};
use talia_kernel::{
    EventFilter, EventSink, EventStream, LegacyTranscripts, SinkError, Subscription,
};
use talia_model::{StoredEvent, ThreadId};
use talia_store::Store;
use tokio::time::Instant;

use crate::backlog::Backlog;
use crate::coalesce::Coalescer;
use crate::encode::Encoder;
use crate::input::Input;
use crate::replay::replay;
use crate::{Live, StreamError};

/// How long an update waits for a later one that replaces it.
pub(crate) const COALESCE_WINDOW: Duration = Duration::from_millis(50);

/// The handler of `orchestration.subscribeThread`.
pub struct ThreadStream {
    pub store: Need<Store>,
    pub sink: Need<dyn EventSink>,
    pub transcripts: Want<dyn LegacyTranscripts>,
}

/// `OrchestrationV2GetThreadProjectionError`. `cause` is what `Schema.Defect`
/// writes: an error as `{ name, message, cause? }`, a reason as its text.
pub(crate) fn failure(thread_id: &ThreadId, message: String, cause: Value) -> RpcError {
    RpcError::Fail(json!({
        "_tag": "OrchestrationV2GetThreadProjectionError",
        "threadId": thread_id.as_str(),
        "message": message,
        "cause": cause,
    }))
}

/// `LegacyV1ThreadImportError`, of a thread of the old format whose transcript
/// could not be converted.
pub(crate) fn unconverted_cause(thread_id: &ThreadId) -> Value {
    json!({
        "name": "LegacyV1ThreadImportError",
        "message": format!("Failed to hydrate transcript for legacy v1 thread {thread_id}."),
    })
}

/// Upstream's error for a thread its store does not have.
pub(crate) fn missing_cause(thread_id: &ThreadId) -> Value {
    json!({
        "name": "ProjectionStoreThreadNotFoundError",
        "message": format!("No orchestration projection exists for thread {thread_id}."),
    })
}

/// A failed read as upstream reports it: the orchestrator's error around the
/// store's.
pub(crate) fn read_cause(thread_id: &ThreadId, error: &StreamError) -> Value {
    let store = if let StreamError::Timeline(talia_timeline::Error::NotFound(_)) = error {
        missing_cause(thread_id)
    } else {
        json!({
            "name": "ProjectionStoreReadError",
            "message": format!("Failed to read orchestration projection for thread {thread_id}."),
        })
    };
    json!({
        "name": "OrchestratorProjectionError",
        "message": format!("Failed to load orchestration projection for thread {thread_id}."),
        "cause": store,
    })
}

fn live(stored: &StoredEvent) -> Live {
    let mut event = stored.event.clone();
    talia_timeline::wire::event(&mut event.draft.body);
    Live {
        sequence: stored.sequence,
        event,
    }
}

impl ThreadStream {
    /// The first chunk, and the sequence the live events follow.
    async fn initial(
        &self,
        input: &Input,
        encoder: &mut Encoder,
    ) -> Result<(Vec<Value>, i64), RpcError> {
        let thread_id = input.thread_id.clone();
        if let Some(transcripts) = self.transcripts.get() {
            let ensured = transcripts.ensure_transcript(&thread_id).await;
            ensured.map_err(|_| {
                failure(
                    &thread_id,
                    format!("Failed to hydrate migrated thread {thread_id}"),
                    unconverted_cause(&thread_id),
                )
            })?;
        }
        if let Some(after) = input.after_sequence {
            let id = thread_id.clone();
            let found = self
                .store
                .get()
                .read(move |conn| replay(conn, &id, after))
                .await
                .map_err(|error| {
                    failure(
                        &thread_id,
                        format!("Failed to prepare orchestration V2 thread {thread_id} replay"),
                        json!(error.to_string()),
                    )
                })?;
            if let Some(found) = found {
                let items = encoder
                    .events(found.events)
                    .map_err(|error| RpcError::Die(error.to_string()))?;
                return Ok((items, found.through));
            }
        }
        let loading = |error: talia_timeline::Error| {
            failure(
                &thread_id,
                format!("Failed to load orchestration V2 thread {thread_id}"),
                read_cause(&thread_id, &StreamError::from(error)),
            )
        };
        let id = thread_id.clone();
        let bounded = input.accept_bounded_snapshot;
        let options = input.snapshot_options();
        let snapshot = self
            .store
            .get()
            .read(move |conn| {
                if bounded {
                    talia_timeline::snapshot_window(conn, &id, &options)
                } else {
                    talia_timeline::snapshot(conn, &id)
                }
            })
            .await
            .map_err(loading)?;
        let sequence = i64::try_from(snapshot.snapshot_sequence).unwrap_or(i64::MAX);
        let response = if bounded {
            talia_timeline::bounded_snapshot(snapshot, input.wire_options())
        } else {
            talia_timeline::full_snapshot(snapshot, input.wire_options())
        }
        .map_err(loading)?;
        let item = encoder.snapshot(response.fields, &response.projection);
        Ok((vec![item], sequence))
    }
}

/// The events of one thread after `after`.
pub(crate) fn subscription(thread_id: &ThreadId, after: i64) -> Subscription {
    Subscription {
        thread_id: Some(thread_id.clone()),
        after_sequence: after,
        through_sequence: None,
        kind: None,
        filter: EventFilter::All,
        bounded: true,
    }
}

/// The live events for a guest, with the updates merged that arrive close together.
pub(crate) struct Paced {
    events: EventStream,
    coalescer: Coalescer,
    deadline: Option<Instant>,
    ended: bool,
}

impl Paced {
    pub fn new(events: EventStream) -> Self {
        Self {
            events,
            coalescer: Coalescer::default(),
            deadline: None,
            ended: false,
        }
    }

    /// What goes out next, never empty. `None` when the events ended.
    pub async fn next(&mut self) -> Result<Option<Vec<Live>>, SinkError> {
        loop {
            if self.ended {
                return Ok(None);
            }
            let deadline = self.deadline;
            let flush = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            };
            let mut ready = Vec::new();
            tokio::select! {
                biased;
                next = self.events.next() => {
                    // Whatever has arrived is merged before any of it is sent.
                    let mut next = Some(next);
                    while let Some(event) = next {
                        match event {
                            Some(Ok(stored)) => ready.extend(self.coalescer.offer(live(&stored)).0),
                            Some(Err(error)) => return Err(error),
                            None => {
                                self.ended = true;
                                break;
                            }
                        }
                        if ready.len() >= crate::coalesce::MAX_PENDING {
                            break;
                        }
                        next = self.events.next().now_or_never();
                    }
                }
                () = flush => ready = self.coalescer.flush(),
            }
            if self.ended || deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                ready.extend(self.coalescer.flush());
            }
            self.deadline = if self.coalescer.is_empty() {
                None
            } else if ready.is_empty() {
                deadline.or_else(|| Some(Instant::now() + COALESCE_WINDOW))
            } else {
                // What is held arrived after the flush.
                Some(Instant::now() + COALESCE_WINDOW)
            };
            if !ready.is_empty() {
                return Ok(Some(ready));
            }
        }
    }
}

/// Sends the live events, merging the updates that arrive close together, or while
/// the client takes a chunk.
async fn follow(
    events: EventStream,
    mut encoder: Encoder,
    thread_id: &ThreadId,
    out: &mut dyn RpcSink,
) -> Result<(), RpcError> {
    let backlog = Backlog::default();
    let send = async {
        while let Some(chunk) = backlog.next().await {
            let items = encoder
                .events(chunk)
                .map_err(|error| RpcError::Die(error.to_string()))?;
            out.send(items).await?;
        }
        Ok(())
    };
    tokio::select! {
        // First, so that whatever has arrived is merged before any of it is sent.
        biased;
        error = backlog.fill(events, thread_id, live) => Err(failure(
            thread_id,
            format!("Failed while streaming orchestration V2 thread {thread_id}"),
            json!(error.to_string()),
        )),
        sent = send => sent,
    }
}

#[async_trait]
impl Streaming for ThreadStream {
    async fn run(&self, request: RpcRequest, out: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input: Input = serde_json::from_value(request.payload)
            .map_err(|error| RpcError::Die(StreamError::from(error).to_string()))?;
        let mut encoder = Encoder::new(&input);
        let serving = async {
            let (mut first, after) = self.initial(&input, &mut encoder).await?;
            // The marker shares the first chunk, so it needs no acknowledgement
            // to arrive.
            if input.request_completion_marker {
                first.push(json!({ "kind": "synchronized" }));
            }
            out.send(first).await?;
            let events = self.sink.get().subscribe(Subscription {
                // `Backlog::fill` takes each event at once.
                bounded: false,
                ..subscription(&input.thread_id, after)
            });
            follow(events, encoder, &input.thread_id, out).await
        };
        tokio::select! {
            () = request.cancelled.cancelled() => Err(RpcError::Interrupted),
            // Boxed: the read and encode futures are large.
            served = Box::pin(serving) => served,
        }
    }
}

/// The service a test or another crate builds directly.
impl ThreadStream {
    pub fn new(store: Arc<Store>, sink: Arc<dyn EventSink>) -> Self {
        Self {
            store: Need::ready(store),
            sink: Need::ready(sink),
            transcripts: Want::absent(),
        }
    }
}
