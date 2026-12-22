//! The message an agent predicts its person sends next, per thread
//! (`promptSuggestionStore` and `subscribePromptSuggestion` of
//! `ProviderSessionManager.ts`). Kept in memory, past the session that said it.

use std::sync::Arc;

use async_trait::async_trait;
use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts::OrchestrationV2SubscribePromptSuggestionInput as Input;
use talia_kernel::{Reads, RecordFilter};
use talia_model::{RunId, ThreadId};
use tokio::sync::watch;

/// Only the most recently updated threads keep one.
const LIMIT: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Suggestion {
    run: RunId,
    text: String,
}

type Latest = IndexMap<ThreadId, Suggestion>;

#[derive(Clone)]
pub(crate) struct Suggestions(Arc<watch::Sender<Latest>>);

impl Default for Suggestions {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(Latest::default())))
    }
}

impl Suggestions {
    /// An empty text takes the thread's suggestion back.
    pub fn put(&self, thread: ThreadId, run: RunId, text: String) {
        self.0.send_modify(|latest| {
            latest.shift_remove(&thread);
            if !text.is_empty() {
                latest.insert(thread, Suggestion { run, text });
                if latest.len() > LIMIT {
                    latest.shift_remove_index(0);
                }
            }
        });
    }
}

/// `orchestration.subscribePromptSuggestion`.
pub(crate) struct Subscribe {
    pub suggestions: Suggestions,
    pub reads: Need<dyn Reads>,
}

impl Subscribe {
    /// A stored suggestion can outlive its thread, so it is looked up.
    async fn shown(&self, thread: &ThreadId, suggestion: Option<&Suggestion>) -> Value {
        let Some(suggestion) = suggestion else {
            return Value::Null;
        };
        let records = self
            .reads
            .get()
            .thread_records(thread, &[], RecordFilter::default())
            .await;
        match records {
            Ok(records) if records.thread.deleted_at.is_none() => {
                json!({ "runId": suggestion.run, "text": suggestion.text })
            }
            _ => Value::Null,
        }
    }
}

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input: Input = serde_json::from_value(request.payload)
            .map_err(|error| RpcError::Die(error.to_string()))?;
        let thread = input.thread_id;
        let mut changes = self.suggestions.0.subscribe();
        let mut stored = changes.borrow_and_update().get(&thread).cloned();
        let mut sent = self.shown(&thread, stored.as_ref()).await;
        sink.send(vec![sent.clone()]).await?;
        loop {
            tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                changed = changes.changed() => if changed.is_err() {
                    return Ok(());
                },
            }
            let next = changes.borrow_and_update().get(&thread).cloned();
            // Other threads' suggestions change the store too.
            if next == stored {
                continue;
            }
            stored = next;
            let value = self.shown(&thread, stored.as_ref()).await;
            if value != sent {
                sent = value;
                sink.send(vec![sent.clone()]).await?;
            }
        }
    }
}
