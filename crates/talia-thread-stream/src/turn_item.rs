//! `orchestration.getTurnItem` (`ws.ts`): one item with the bodies a snapshot
//! leaves out, asked for when a row is opened.

use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, Unary};
use talia_model::{ThreadId, TurnItemId};
use talia_store::Store;

use crate::StreamError;
use crate::command_output::CommandOutputHub;
use crate::subscribe::{failure, read_cause};

/// `revision` is only how a client names its cache entry.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    thread_id: ThreadId,
    item_id: TurnItemId,
}

/// The handler of `orchestration.getTurnItem`.
pub struct GetTurnItem {
    pub(crate) store: Need<Store>,
    /// What running commands have printed.
    pub(crate) output: Arc<CommandOutputHub>,
}

/// The service a test or another crate builds directly.
impl GetTurnItem {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store: Need::ready(store),
            output: Arc::default(),
        }
    }
}

#[async_trait]
impl Unary for GetTurnItem {
    async fn call(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let input: Input = serde_json::from_value(request.payload)
            .map_err(|error| RpcError::Die(error.to_string()))?;
        let thread_id = input.thread_id.clone();
        let read = move |conn: &_| {
            let item = talia_timeline::turn_item(conn, &input.thread_id, &input.item_id)?;
            Ok::<_, StreamError>(item)
        };
        let item = self.store.get().read(read).await.map_err(|error| {
            tracing::debug!(%error, %thread_id, "a turn item could not be read");
            let cause = read_cause(&thread_id, &error);
            failure(&thread_id, "Failed to load turn item".into(), cause)
        })?;
        let item = item.map(|item| self.output.live_output(item));
        // One whose output was deleted is no longer available, and says so.
        let item = item
            .filter(|item| !talia_timeline::is_expired(item))
            .map(talia_timeline::detail);
        Ok(json!({ "item": item }))
    }
}
