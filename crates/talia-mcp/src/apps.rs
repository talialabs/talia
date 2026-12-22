//! `mcpApps.*` (`McpAppRequests.ts`, `McpAppModelContext.ts`): what an app in a
//! tool card asks of the server it came from, through the agent of the thread
//! that ran the tool, and the notes it leaves for the model. Nothing here starts
//! a session: an app that is only looked at spends no turn.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{Need, Registry, RpcError, RpcRequest, Want};
use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relation;
use talia_contracts_rpc::{
    McpAppCallToolInput, McpAppCallToolResult, McpAppReadResourceInput, McpAppReadResourceResult,
    McpAppRequestErrorReason as Reason, McpAppToolInfo, McpAppToolInfoInput,
    McpAppUpdateModelContextInput,
};
use talia_kernel::{Env, Reads, RecordFilter, Sessions};
use talia_model::{ProviderThread, ProviderThreadId, RecordField, ThreadId, TurnItem, TurnItemId};
use talia_prims::DateTimeUtc;
use talia_provider::{AdapterError, AppContext, AppContextNotes, SessionRuntime};
use talia_store::rusqlite::{Row, params};
use talia_store::{FromRow, Query as _, Store};

/// The most one app can leave for the model (`MCP_APP_MODEL_CONTEXT_MAX_BYTES`).
const MAX_NOTE_BYTES: usize = 16 * 1024;

pub(crate) fn register(app: &mut Registry) {
    let notes = Arc::new(Notes {
        store: app.wants::<Store>(),
        env: app.needs::<Env>(),
    });
    let apps = Arc::new(Apps {
        reads: app.needs::<dyn Reads>(),
        sessions: app.wants::<dyn Sessions>(),
        notes: Arc::clone(&notes),
    });
    app.provides::<dyn AppContextNotes>(notes);
    let own = Arc::clone(&apps);
    app.unary("mcpApps.toolInfo", move |request: RpcRequest| {
        let own = Arc::clone(&own);
        async move { answer(own.tool_info(payload(request)?).await?) }
    });
    let own = Arc::clone(&apps);
    app.unary("mcpApps.callTool", move |request: RpcRequest| {
        let own = Arc::clone(&own);
        async move { answer(own.call_tool(payload(request)?).await?) }
    });
    let own = Arc::clone(&apps);
    app.unary("mcpApps.readResource", move |request: RpcRequest| {
        let own = Arc::clone(&own);
        async move { answer(own.read_resource(payload(request)?).await?) }
    });
    app.unary("mcpApps.updateModelContext", move |request: RpcRequest| {
        let own = Arc::clone(&apps);
        async move {
            own.update_model_context(payload(request)?).await?;
            Ok(Value::Null)
        }
    });
}

fn payload<T: DeserializeOwned>(request: RpcRequest) -> Result<T, RpcError> {
    serde_json::from_value(request.payload)
        .map_err(|_| RpcError::Die("Invalid MCP app request.".to_owned()))
}

fn answer(value: impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|error| RpcError::Die(error.to_string()))
}

/// `McpAppRequestError`.
fn refused(thread_id: &ThreadId, reason: Reason) -> RpcError {
    refusal(thread_id, reason, None)
}

fn refusal(thread_id: &ThreadId, reason: Reason, cause: Option<Value>) -> RpcError {
    let mut error = json!({
        "_tag": "McpAppRequestError",
        "threadId": thread_id,
        "reason": reason.as_str(),
    });
    if let Some(cause) = cause {
        error["cause"] = cause;
    }
    RpcError::Fail(error)
}

fn failed(thread_id: &ThreadId, name: &str, message: impl std::fmt::Display) -> RpcError {
    let cause = json!({ "name": name, "message": message.to_string() });
    refusal(thread_id, Reason::RequestFailed, Some(cause))
}

fn agent_failed(thread_id: &ThreadId, error: &AdapterError) -> RpcError {
    let (reason, name) = match error {
        AdapterError::SessionStopped { .. } => {
            (Reason::SessionStopped, "ProviderAdapterSessionStoppedError")
        }
        _ => (Reason::RequestFailed, "ProviderAdapterProtocolError"),
    };
    let cause = json!({ "name": name, "message": error.to_string() });
    refusal(thread_id, reason, Some(cause))
}

/// The app a tool call shows, and the provider thread that made it.
struct Shown {
    server: String,
    tool: String,
    provider_thread: ProviderThreadId,
}

/// An app whose thread's agent can be asked.
struct Live {
    server: String,
    thread: ProviderThread,
    session: Arc<dyn SessionRuntime>,
}

struct Apps {
    reads: Need<dyn Reads>,
    sessions: Want<dyn Sessions>,
    notes: Arc<Notes>,
}

impl Apps {
    async fn shown(&self, thread_id: &ThreadId, item_id: &TurnItemId) -> Result<Shown, RpcError> {
        let item = self.reads.get().turn_item(thread_id, item_id).await;
        let item = item.map_err(|error| failed(thread_id, "OrchestratorError", error))?;
        let shown = match item {
            Some(TurnItem::DynamicTool(item)) => {
                let name = item.tool_name.as_ref().map(|name| name.as_str());
                let output = item.output.clone().flatten();
                let app = output.and_then(|output| talia_timeline::mcp_app_of_tool(name, &output));
                let text = |key: &str| Some(app.as_ref()?.get(key)?.as_str()?.to_owned());
                match (text("server"), text("tool"), item.provider_thread_id) {
                    (Some(server), Some(tool), Some(provider_thread)) => Some(Shown {
                        server,
                        tool,
                        provider_thread,
                    }),
                    _ => None,
                }
            }
            _ => None,
        };
        shown.ok_or_else(|| refused(thread_id, Reason::NotAnApp))
    }

    async fn live(&self, thread_id: &ThreadId, item_id: &TurnItemId) -> Result<Live, RpcError> {
        let shown = self.shown(thread_id, item_id).await?;
        let fields = [RecordField::ProviderThreads];
        let reads = self.reads.get();
        let records = reads.thread_records(thread_id, &fields, RecordFilter::default());
        let records = records.await;
        let records = records.map_err(|error| failed(thread_id, "OrchestratorError", error))?;
        let stopped = || refused(thread_id, Reason::SessionStopped);
        let thread = (records.provider_threads.into_iter())
            .find(|thread| thread.id == shown.provider_thread)
            .ok_or_else(stopped)?;
        let session_id = thread.provider_session_id.as_ref().ok_or_else(stopped)?;
        let sessions = self.sessions.get().ok_or_else(stopped)?;
        let session = sessions.get(session_id).await.ok_or_else(stopped)?;
        if session.mcp_apps().is_none() {
            return Err(refused(thread_id, Reason::ProviderUnsupported));
        }
        Ok(Live {
            server: shown.server,
            thread,
            session,
        })
    }

    /// The tool of this name as the app's server lists it now.
    async fn tool(
        thread_id: &ThreadId,
        live: &Live,
        name: &str,
    ) -> Result<Option<Value>, RpcError> {
        let apps = (live.session.mcp_apps())
            .ok_or_else(|| refused(thread_id, Reason::ProviderUnsupported))?;
        let tools = apps.list_tools(&live.thread, &live.server).await;
        let tools = tools.map_err(|error| agent_failed(thread_id, &error))?;
        Ok(tools.into_iter().find(|tool| tool["name"] == name))
    }

    async fn tool_info(&self, input: McpAppToolInfoInput) -> Result<McpAppToolInfo, RpcError> {
        let live = self.live(&input.thread_id, &input.item_id).await?;
        let tool = Self::tool(&input.thread_id, &live, input.name.as_str()).await?;
        let annotation = |key: &str| tool.as_ref()?.get("annotations")?.get(key);
        let title = annotation("title").and_then(Value::as_str);
        Ok(McpAppToolInfo {
            callable: tool.as_ref().is_some_and(callable_by_app),
            read_only: annotation("readOnlyHint") == Some(&Value::Bool(true)),
            title: title.map(|title| Some(title.to_owned())),
            tool: tool.map(Some),
        })
    }

    async fn call_tool(
        &self,
        input: McpAppCallToolInput,
    ) -> Result<McpAppCallToolResult, RpcError> {
        let thread_id = &input.thread_id;
        let live = self.live(thread_id, &input.item_id).await?;
        // Hidden tools are refused here: what the app's frame checks binds
        // nobody.
        let name = input.name.as_str();
        let tool = Self::tool(thread_id, &live, name).await?;
        if !tool.as_ref().is_some_and(callable_by_app) {
            return Err(refused(thread_id, Reason::ToolNotCallable));
        }
        let apps = (live.session.mcp_apps())
            .ok_or_else(|| refused(thread_id, Reason::ProviderUnsupported))?;
        let arguments = Value::Object(input.arguments.into_iter().collect());
        let result = apps.call_tool(&live.thread, &live.server, name, arguments);
        let result = result
            .await
            .map_err(|error| agent_failed(thread_id, &error))?;
        serde_json::from_value(result)
            .map_err(|error| failed(thread_id, "ProviderAdapterProtocolError", error))
    }

    async fn read_resource(
        &self,
        input: McpAppReadResourceInput,
    ) -> Result<McpAppReadResourceResult, RpcError> {
        let thread_id = &input.thread_id;
        let live = self.live(thread_id, &input.item_id).await?;
        let apps = (live.session.mcp_apps())
            .ok_or_else(|| refused(thread_id, Reason::ProviderUnsupported))?;
        let read = apps.read_resource(&live.thread, &live.server, input.uri.as_str());
        let read = read
            .await
            .map_err(|error| agent_failed(thread_id, &error))?;
        serde_json::from_value(read)
            .map_err(|error| failed(thread_id, "ProviderAdapterProtocolError", error))
    }

    /// Whether `thread_id` is `ancestor`, or a fork of a fork of it.
    async fn descends_from(
        &self,
        thread_id: &ThreadId,
        ancestor: &ThreadId,
    ) -> Result<bool, RpcError> {
        let mut seen = HashSet::new();
        let mut current = Some(thread_id.clone());
        while let Some(id) = current {
            if id == *ancestor {
                return Ok(true);
            }
            if !seen.insert(id.clone()) {
                break;
            }
            let thread = self.reads.get().find_thread(&id).await;
            let thread = thread.map_err(|error| failed(thread_id, "OrchestratorError", error))?;
            let Some(thread) = thread else {
                let message = format!("Failed to load orchestration projection for thread {id}.");
                let below = format!("No orchestration projection exists for thread {id}.");
                let cause = json!({
                    "name": "OrchestratorProjectionError",
                    "message": message,
                    "cause": { "name": "ProjectionStoreThreadNotFoundError", "message": below },
                });
                return Err(refusal(thread_id, Reason::RequestFailed, Some(cause)));
            };
            let lineage = thread.lineage;
            current = match lineage.relationship_to_parent {
                Some(Relation::Fork) => lineage.parent_thread_id,
                _ => None,
            };
        }
        Ok(false)
    }

    async fn update_model_context(
        &self,
        input: McpAppUpdateModelContextInput,
    ) -> Result<(), RpcError> {
        let thread_id = &input.thread_id;
        let app = self.shown(thread_id, &input.item_id).await?;
        // A note belongs only to the app's thread or one forked from it.
        let conversation = &input.conversation_thread_id;
        if !self.descends_from(conversation, thread_id).await? {
            return Err(refused(thread_id, Reason::NotAnApp));
        }
        let mut texts = Vec::new();
        for block in input.content.flatten().unwrap_or_default() {
            match (block.get("type").and_then(Value::as_str), block.get("text")) {
                (Some("text"), Some(Value::String(text))) => texts.push(text.clone()),
                _ => return Err(refused(thread_id, Reason::UnsupportedContent)),
            }
        }
        if let Some(content) = input.structured_content.flatten() {
            let content = Value::Object(content.into_iter().collect());
            let written = talia_json::to_string(&content)
                .map_err(|error| failed(thread_id, "Error", error))?;
            texts.push(written);
        }
        let text = texts.join("\n");
        if text.len() > MAX_NOTE_BYTES {
            return Err(failed(thread_id, "Error", "Model context is too large."));
        }
        let note = Note {
            item_id: input.item_id.to_string(),
            server: app.server,
            tool: app.tool,
            text,
        };
        (self.notes.set(conversation, note).await)
            .map_err(|error| failed(thread_id, "McpAppModelContextError", error))
    }
}

/// `mcpAppToolCallableByApp`.
fn callable_by_app(tool: &Value) -> bool {
    let visibility = tool.get("_meta").and_then(|meta| meta.get("ui"));
    match visibility.and_then(|ui| ui.get("visibility")) {
        Some(Value::Array(visibility)) => visibility.iter().any(|one| one == "app"),
        _ => true,
    }
}

struct Note {
    item_id: String,
    server: String,
    tool: String,
    text: String,
}

/// A note as `forThread` gives it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    item_id: String,
    server: String,
    tool: String,
    text: String,
    updated_at: String,
}

impl FromRow for Entry {
    fn from_row(row: &Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            item_id: row.get(0)?,
            server: row.get(1)?,
            tool: row.get(2)?,
            text: row.get(3)?,
            updated_at: row.get(4)?,
        })
    }
}

/// `McpAppModelContext`: the table `mcp_app_model_context`.
struct Notes {
    store: Want<Store>,
    env: Need<Env>,
}

impl Notes {
    fn store(&self) -> Result<&Arc<Store>, &'static str> {
        self.store.get().ok_or("There is no store for app notes.")
    }

    /// An empty text removes what the app had said.
    async fn set(&self, thread_id: &ThreadId, note: Note) -> Result<(), String> {
        let thread_id = thread_id.to_string();
        let now = self.env.get().clock.now_millis();
        let now = DateTimeUtc::from_millis(now).map_or_else(String::new, DateTimeUtc::format_iso);
        let store = self.store()?;
        store
            .write(move |tx| -> talia_store::Result<()> {
                if talia_prims::js::trim(&note.text).is_empty() {
                    tx.run(
                        "DELETE FROM mcp_app_model_context WHERE thread_id = ?1 AND item_id = ?2",
                        params![thread_id, note.item_id],
                    )?;
                    return Ok(());
                }
                tx.run(
                    "INSERT INTO mcp_app_model_context \
                     (thread_id, item_id, server, tool, text, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                     ON CONFLICT(thread_id, item_id) \
                     DO UPDATE SET text = excluded.text, updated_at = excluded.updated_at",
                    params![
                        thread_id,
                        note.item_id,
                        note.server,
                        note.tool,
                        note.text,
                        now
                    ],
                )?;
                Ok(())
            })
            .await
            .map_err(|error| error.to_string())
    }

    /// The notes of a thread that still count: not those of a run rolled back
    /// here, nor those from before the last `/clear`.
    async fn for_thread(&self, thread_id: &ThreadId) -> Result<Vec<Entry>, String> {
        let thread_id = thread_id.to_string();
        let store = self.store()?;
        store
            .read(move |conn| -> talia_store::Result<_> {
                conn.all(include_str!("apps/notes.sql"), params![thread_id])
            })
            .await
            .map_err(|error| error.to_string())
    }
}

#[async_trait]
impl AppContextNotes for Notes {
    async fn for_provider(&self, thread_id: &ThreadId) -> Vec<AppContext> {
        let entries = match self.for_thread(thread_id).await {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!(%thread_id, %error, "could not read the notes of MCP apps");
                Vec::new()
            }
        };
        let note = |entry: Entry| {
            // The item's id alone is unique and needs no escaping; a server's
            // or a tool's name would break the tag Codex wraps a note in.
            let id = entry.item_id.chars().map(|c| match c {
                c if c.is_ascii_alphanumeric() || "_.-".contains(c) => c,
                _ => '_',
            });
            AppContext {
                key: format!("mcp_app_{}", id.collect::<String>()),
                text: entry.text,
                updated_at: Some(entry.updated_at),
            }
        };
        entries.into_iter().map(note).collect()
    }
}
