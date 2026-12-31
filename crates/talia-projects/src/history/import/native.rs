//! The history of a thread's native session, copied into the thread
//! (`AgentSessionImporter.ts` `importNativeHistory`). A launch with an
//! imported native session binds the thread to it; this reads the session back
//! through its adapter, which replays it into the adapter's own snapshot only.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_contracts::OrchestrationV2ConversationMessageRole as MessageRole;
use talia_kernel::{
    Cause, Dispatcher, Env, EventSink, NativeHistory, Reads, RecordFilter, SignInGate, SignInPass,
    Write, cause, native_history_pending,
};
use talia_model::{RecordField, ThreadId, ThreadRecords};
use talia_provider::{AdapterCatalog, OpenSession, RuntimePolicy, SessionRuntime, ThreadSnapshot};

use super::{PREFIX, event, history_item, message_events};
use crate::history::import::parse::{Message, Role};

/// `NATIVE_HISTORY_READ_TIMEOUT`.
const READ_TIMEOUT: Duration = Duration::from_secs(120);
const SIGNING_IN: &str = "Provider sign-in is changing. Try again after it finishes.";

pub(crate) struct Native {
    pub env: Need<Env>,
    pub reads: Want<dyn Reads>,
    pub sink: Want<dyn EventSink>,
    pub dispatcher: Want<dyn Dispatcher>,
    pub adapters: Want<dyn AdapterCatalog>,
    pub sign_ins: Want<dyn SignInGate>,
}

/// One message of the session as it is copied.
enum Copied {
    Said(Message),
    Thought { text: String, at: String },
}

impl Native {
    /// The thread's records while it still lacks its history.
    async fn pending(&self, thread_id: &ThreadId) -> Result<Option<ThreadRecords>, Cause> {
        let reads = self.reads.get().ok_or_else(|| cause("no reads"))?;
        let fields = [RecordField::ProviderThreads, RecordField::Runs];
        let records = reads
            .thread_records(thread_id, &fields, RecordFilter::default())
            .await
            .map_err(|error| cause(error.to_string()))?;
        let thread = &records.thread;
        let lacks = thread.deleted_at.is_none()
            && native_history_pending(thread.history_origin.flatten(), !records.runs.is_empty());
        Ok(lacks.then_some(records))
    }

    /// Opens the thread's native session and reads what it replayed.
    async fn snapshot(
        &self,
        records: &ThreadRecords,
        workspace_root: &str,
    ) -> Result<Option<ThreadSnapshot>, Cause> {
        let thread = &records.thread;
        let bound = records.provider_threads.iter().find(|candidate| {
            candidate.app_thread_id.as_ref() == Some(&thread.id)
                && candidate.native_thread_ref.is_some()
        });
        let Some(provider_thread) = bound else {
            return Ok(None);
        };
        let native = provider_thread.native_thread_ref.as_ref();
        let Some(native_id) = native.and_then(|native| native.native_id.as_ref()) else {
            return Ok(None);
        };
        let env = self.env.get();
        let provider_session_id = talia_prims::ids::provider_session(
            provider_thread.provider_instance_id.as_str(),
            thread.id.as_str(),
            &env.uuids.v4(),
        );
        let instance = thread.model_selection.instance_id.clone();
        let adapters = self.adapters.get().ok_or_else(|| cause("no providers"))?;
        let adapter = adapters.get(&instance).await.ok_or_else(|| {
            cause(format!(
                "No orchestration provider adapter is registered for {instance}."
            ))
        })?;
        // Admitted against sign-in changes, like any other open.
        let pass = match self.sign_ins.get() {
            Some(sign_ins) => sign_ins.admit(&instance)?,
            None => SignInPass::default(),
        };
        let cwd = thread.worktree_path.as_ref().map(ToString::to_string);
        let metadata = provider_thread.native_metadata.as_ref();
        let input = OpenSession {
            thread_id: thread.id.clone(),
            provider_session_id: provider_session_id
                .as_str()
                .try_into()
                .map_err(|error| cause(format!("{error}")))?,
            model_selection: thread.model_selection.clone(),
            runtime_policy: RuntimePolicy {
                runtime_mode: thread.runtime_mode,
                interaction_mode: thread.interaction_mode,
                cwd: Some(cwd.unwrap_or_else(|| workspace_root.to_owned())),
                approval_policy: None,
                sandbox_policy: None,
                max_runtime_mode: None,
                workspace: None,
                environment: Default::default(),
            },
            allow_prompt_suggestions: false,
            background_compaction: false,
            resume_from: None,
            initial_native_thread_id: Some(native_id.to_string()),
            item_identity_v2: metadata
                .is_some_and(|metadata| metadata.item_identity_version.flatten().is_some()),
        };

        let mut opened: Option<Arc<dyn SessionRuntime>> = None;
        let read = async {
            let session = adapter.open_session(input).await.map_err(cause)?;
            let runtime = opened.insert(session.runtime);
            // Nobody wants what the adapter reports while it reads, and its queue has no limit:
            // unread, it would grow with the history.
            let mut events = session.events;
            tokio::spawn(async move { while events.recv().await.is_some() {} });
            runtime
                .read_thread_snapshot(provider_thread)
                .await
                .map_err(cause)
        };
        let read = talia_prims::clock::timeout(&*env.clock, READ_TIMEOUT, read);
        let read = tokio::select! {
            biased;
            () = pass.withdrawn() => Err(cause(SIGNING_IN)),
            read = read => read.unwrap_or_else(|| Err(cause("Reading the session timed out."))),
        };
        if let Some(runtime) = opened {
            runtime.close().await;
        }
        read.map(Some)
    }

    /// Writes the messages and marks the thread as holding its history. Thread
    /// commands write whole thread rows, so their lock is held from the
    /// re-read through the write to keep both this marker and their changes.
    async fn commit(&self, thread_id: &ThreadId, copied: &[Copied]) -> Result<usize, Cause> {
        let _lock = match self.dispatcher.get() {
            Some(dispatcher) => Some(dispatcher.lock_thread(thread_id).await),
            None => None,
        };
        let Some(current) = self.pending(thread_id).await? else {
            return Ok(0);
        };
        let thread = thread_id.as_str();
        let now = json!(self.env.get().now());
        let now = now.as_str().unwrap_or_default();
        let mut events = Vec::new();
        for (index, copied) in copied.iter().enumerate() {
            let written = match copied {
                Copied::Said(message) => message_events(thread, index, message),
                Copied::Thought { text, at } => thought(thread, index, text, at),
            };
            events.extend(written.map_err(|error| cause(error.to_string()))?);
        }
        let mut held = serde_json::to_value(&current.thread).map_err(cause)?;
        held["historyOrigin"] = json!("v1_import");
        let mut marker = event(
            format!("{PREFIX}:thread:{thread}:native-history"),
            thread,
            now,
            "thread.metadata-updated",
            held,
        )
        .map_err(|error| cause(error.to_string()))?;
        marker.draft.provider_instance_id = Some(current.thread.provider_instance_id.clone());
        events.push(marker);
        let sink = self.sink.get().ok_or_else(|| cause("no event log"))?;
        let write = Write {
            events,
            ..Write::default()
        };
        sink.write(write)
            .await
            .map_err(|error| cause(error.to_string()))?;
        Ok(copied.len())
    }
}

/// The turn item of a reply that was thought and not said.
fn thought(
    thread: &str,
    index: usize,
    text: &str,
    at: &str,
) -> Result<Vec<talia_model::Event>, talia_app::RpcError> {
    let own = json!({ "type": "reasoning", "text": text, "streaming": false });
    let (id, item) = history_item(thread, index, at, own);
    Ok(vec![event(id, thread, at, "turn-item.updated", item)?])
}

/// The user's and the agent's messages that say something.
fn copied(snapshot: &ThreadSnapshot) -> Vec<Copied> {
    let messages = snapshot.messages.iter().filter_map(|message| {
        let role = match message.role {
            MessageRole::User => Role::User,
            MessageRole::Assistant => Role::Assistant,
            MessageRole::System => return None,
        };
        let text = message.text.to_string();
        if talia_prims::js::trim(&text).is_empty() {
            return None;
        }
        let at = match serde_json::to_value(message.created_at) {
            Ok(Value::String(at)) => at,
            _ => return None,
        };
        Some(if snapshot.reasoning_messages.contains(&message.id) {
            Copied::Thought { text, at }
        } else {
            Copied::Said(Message {
                role,
                text,
                created_at: at,
            })
        })
    });
    messages.collect()
}

#[async_trait]
impl NativeHistory for Native {
    async fn import_native_history(
        &self,
        thread_id: &ThreadId,
        workspace_root: &str,
    ) -> Result<usize, Cause> {
        let Some(records) = self.pending(thread_id).await? else {
            return Ok(0);
        };
        let Some(snapshot) = self.snapshot(&records, workspace_root).await? else {
            return Ok(0);
        };
        // Loading the session can take a while, and the thread is usable
        // meanwhile.
        self.commit(thread_id, &copied(&snapshot)).await
    }
}

#[cfg(test)]
mod tests;
