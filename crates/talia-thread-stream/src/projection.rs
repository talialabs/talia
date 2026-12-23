//! `orchestration.getThreadProjection` (`ws.ts`): the lists a caller names,
//! or the thread's bounded window.

use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, Unary, Want};
use talia_kernel::LegacyTranscripts;
use talia_model::{NodeId, RecordField, ThreadId};
use talia_store::Store;
use talia_store::rusqlite::Connection;
use talia_timeline::{Projection, SnapshotOptions, policy, snapshot_window, thread_records, wire};

use crate::StreamError;
use crate::subscribe::{failure, missing_cause, read_cause, unconverted_cause};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    thread_id: ThreadId,
    #[serde(default)]
    accept_pruned_off_window_messages: bool,
    /// The lists wanted beside `thread`; without it, the bounded snapshot.
    #[serde(default)]
    fields: Option<Vec<Field>>,
    /// Narrows `subagents` to one.
    #[serde(default)]
    subagent_id: Option<NodeId>,
    #[serde(default)]
    omit_checkpoint_files: bool,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Field {
    Runs,
    Attempts,
    Nodes,
    Subagents,
    ProviderSessions,
    ProviderThreads,
    ProviderTurns,
    RuntimeRequests,
    Messages,
    Plans,
    TurnItems,
    CheckpointScopes,
    Checkpoints,
    ContextHandoffs,
    ContextTransfers,
}

impl From<Field> for RecordField {
    fn from(field: Field) -> Self {
        match field {
            Field::Runs => Self::Runs,
            Field::Attempts => Self::Attempts,
            Field::Nodes => Self::Nodes,
            Field::Subagents => Self::Subagents,
            Field::ProviderSessions => Self::ProviderSessions,
            Field::ProviderThreads => Self::ProviderThreads,
            Field::ProviderTurns => Self::ProviderTurns,
            Field::RuntimeRequests => Self::RuntimeRequests,
            Field::Messages => Self::Messages,
            Field::Plans => Self::Plans,
            Field::TurnItems => Self::TurnItems,
            Field::CheckpointScopes => Self::CheckpointScopes,
            Field::Checkpoints => Self::Checkpoints,
            Field::ContextHandoffs => Self::ContextHandoffs,
            Field::ContextTransfers => Self::ContextTransfers,
        }
    }
}

/// `sliceProjection`: the named lists and nothing made from the others.
fn slice(mut all: Projection, fields: &[RecordField], subagent: Option<&NodeId>) -> Projection {
    macro_rules! keep {
        ($($field:ident => $list:ident),* $(,)?) => {
            $(if !fields.contains(&RecordField::$field) {
                all.$list.clear();
            })*
        };
    }
    keep!(
        Runs => runs,
        Attempts => attempts,
        Nodes => nodes,
        Subagents => subagents,
        ProviderSessions => provider_sessions,
        ProviderThreads => provider_threads,
        ProviderTurns => provider_turns,
        RuntimeRequests => runtime_requests,
        Messages => messages,
        Plans => plans,
        TurnItems => turn_items,
        CheckpointScopes => checkpoint_scopes,
        Checkpoints => checkpoints,
        ContextHandoffs => context_handoffs,
        ContextTransfers => context_transfers,
    );
    if let Some(subagent) = subagent {
        all.subagents.retain(|one| one.id == *subagent);
    }
    all.visible_turn_items = Vec::new();
    all.updated_at = all.thread.updated_at;
    all
}

fn load(conn: &Connection, input: &Input) -> Result<Value, StreamError> {
    let fields: Option<Vec<RecordField>> = input
        .fields
        .as_ref()
        .map(|fields| fields.iter().map(|field| (*field).into()).collect());
    let subagent = input.subagent_id.as_ref();
    let omit = input.omit_checkpoint_files;
    // Items and messages are only ever read through the window, so that no
    // caller can have a whole transcript built.
    let narrow = fields.as_ref().filter(|fields| {
        !fields.contains(&RecordField::TurnItems) && !fields.contains(&RecordField::Messages)
    });
    let projection = if let Some(fields) = narrow {
        let records = match thread_records(conn, &input.thread_id, fields) {
            // The store had the thread, so it is the handler that says it is gone.
            Err(talia_timeline::Error::NotFound(id))
                if talia_timeline::thread_record(conn, &id).is_ok() =>
            {
                return Err(StreamError::Deleted(id));
            }
            records => records?,
        };
        let mut records = slice(records, fields, subagent);
        if omit {
            wire::omit_checkpoint_files(&mut records);
        }
        wire::projection(&mut records, false);
        records
    } else {
        let prune = input.accept_pruned_off_window_messages;
        let options = SnapshotOptions {
            row_limit: policy::SNAPSHOT_ROW_LIMIT,
            user_turn_limit: None,
            prune_off_window_messages: prune,
            detach_prompt: false,
            fold: None,
        };
        let snapshot = snapshot_window(conn, &input.thread_id, &options)?;
        let mut projection = snapshot.projection;
        wire::projection(&mut projection, false);
        if omit {
            wire::omit_checkpoint_files(&mut projection);
        }
        let bounded = talia_timeline::bounded::bounded(
            projection,
            snapshot.snapshot_sequence,
            &policy::PAGE,
            prune,
            None,
        )
        .projection;
        match &fields {
            Some(fields) => slice(bounded, fields, subagent),
            None => bounded,
        }
    };
    Ok(serde_json::to_value(&projection)?)
}

/// The handler of `orchestration.getThreadProjection`.
pub struct GetThreadProjection {
    pub(crate) store: Need<Store>,
    pub(crate) transcripts: Want<dyn LegacyTranscripts>,
}

/// The service a test or another crate builds directly.
impl GetThreadProjection {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store: Need::ready(store),
            transcripts: Want::absent(),
        }
    }
}

#[async_trait]
impl Unary for GetThreadProjection {
    async fn call(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let input: Input = serde_json::from_value(request.payload)
            .map_err(|error| RpcError::Die(error.to_string()))?;
        let thread_id = input.thread_id.clone();
        if let Some(transcripts) = self.transcripts.get() {
            let ensured = transcripts.ensure_transcript(&thread_id).await;
            ensured.map_err(|_| {
                let cause = json!({
                    "name": "OrchestratorProjectionError",
                    "message": format!(
                        "Failed to load orchestration projection for thread {thread_id}."
                    ),
                    "cause": unconverted_cause(&thread_id),
                });
                failure(
                    &thread_id,
                    format!("Failed to load orchestration V2 thread {thread_id}"),
                    cause,
                )
            })?;
        }
        self.store
            .get()
            .read(move |conn| load(conn, &input))
            .await
            .map_err(|error| {
                tracing::debug!(%error, %thread_id, "a thread projection could not be read");
                let cause = match error {
                    StreamError::Deleted(_) => missing_cause(&thread_id),
                    error => read_cause(&thread_id, &error),
                };
                failure(
                    &thread_id,
                    format!("Failed to load orchestration V2 thread {thread_id}"),
                    cause,
                )
            })
    }
}
