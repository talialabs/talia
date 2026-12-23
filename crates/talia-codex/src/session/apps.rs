//! MCP apps: reading the app of a finished call, and what an app in a card asks
//! the app-server (`CodexAdapter.mcpApps`). What an app may do is checked before
//! it gets here (`talia-mcp`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_claude::{McpAppSource, StoredMcpApp, snapshot_mcp_app};
use talia_model::{ProviderThread, ThreadId};
use talia_prims::clock::timeout;
use talia_provider::{AdapterError, McpApps};

use super::runtime::CodexSession;
use super::{Failed, Shared, required_native_id};
use crate::adapter::protocol;

/// A hung read must not hold the run's events open (`MCP_APP_CAPTURE_TIMEOUT`).
const CAPTURE: Duration = Duration::from_secs(20);

/// A call whose app is to be read.
pub(super) struct Capture {
    pub turn: String,
    pub item: String,
    pub thread: ThreadId,
    pub native_thread: Option<String>,
    pub server: String,
    pub tool: String,
    pub uri: String,
}

impl Shared {
    /// Keeps the app's document and shows the call's row. Given up when the row
    /// is settled without it, or the session ends.
    pub(super) async fn capture_app(self: Arc<Self>, capture: Capture) {
        let gone =
            self.while_open(|state| !state.events.is_capturing(&capture.turn, &capture.item));
        let stored = tokio::select! {
            () = gone => return,
            stored = self.read_app(&capture) => stored,
        };
        if self.ended.is_cancelled() {
            return;
        }
        let mut kept = stored;
        self.update(|state, now| {
            let reference = kept.as_ref().and_then(StoredMcpApp::reference);
            let (shown, step) =
                state
                    .events
                    .app_captured(&capture.turn, &capture.item, reference, now);
            if shown && let Some(stored) = kept.take() {
                stored.take();
            }
            step
        });
    }

    /// `None` when there is nothing to show but a plain row. A document that is
    /// not taken is removed again.
    async fn read_app(&self, capture: &Capture) -> Option<StoredMcpApp> {
        let host = &self.adapter.host;
        let read = async {
            let thread = capture.native_thread.as_deref()?;
            let params =
                json!({ "threadId": thread, "server": capture.server, "uri": capture.uri });
            let read = self
                .client
                .request("mcpServer/resource/read", Some(params))
                .await;
            let read = read
                .inspect_err(|error| {
                    tracing::warn!(%error, server = capture.server, "could not read an MCP app");
                })
                .ok()?;
            let (dir, uuid) = (host.attachments_dir.clone(), host.env.uuids.v4());
            let (thread, server) = (capture.thread.clone(), capture.server.clone());
            let (tool, uri) = (capture.tool.clone(), capture.uri.clone());
            // Writing goes on when the time runs out, and then nobody takes the
            // document.
            let stored = tokio::task::spawn_blocking(move || {
                let source = McpAppSource {
                    thread: &thread,
                    server: &server,
                    tool: &tool,
                    uri: &uri,
                };
                let contents = read["contents"].as_array()?;
                let reference = snapshot_mcp_app(&dir, &uuid, &source, contents)?;
                Some(StoredMcpApp::new(&dir, reference))
            });
            stored.await.ok().flatten()
        };
        let read = timeout(&*host.env.clock, CAPTURE, read).await;
        read.unwrap_or_else(|| {
            tracing::warn!("capturing an MCP app took too long");
            None
        })
    }

    /// `mcpServerStatus/list`, `mcpServer/tool/call` and
    /// `mcpServer/resource/read` of the thread, which is loaded again if Codex
    /// let it go.
    async fn ask_app(
        self: &Arc<Self>,
        thread: &ProviderThread,
        method: &'static str,
        failed: &'static str,
        params: impl FnOnce(&str) -> Value,
    ) -> Result<Value, AdapterError> {
        let native = required_native_id(thread)?;
        let answer = self
            .with_loaded(thread, native, method, params(native))
            .await;
        answer.map_err(|error: Failed| {
            tracing::warn!(%error, method, "Codex did not answer an MCP app");
            protocol(failed)
        })
    }
}

#[async_trait]
impl McpApps for CodexSession {
    async fn list_tools(
        &self,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<Vec<Value>, AdapterError> {
        let failed = "Failed to list Codex MCP tools.";
        let answer = self.shared().ask_app(thread, "mcpServerStatus/list", failed, |native| {
            json!({ "threadId": native, "serverName": server, "detail": "toolsAndAuthOnly" })
        });
        let mut answer = answer.await?;
        let mut entries = answer["data"].as_array_mut().into_iter().flatten();
        let entry = entries.find(|entry| entry["name"] == server);
        let tools = entry.and_then(|entry| entry["tools"].as_object_mut());
        let tools = tools.map(std::mem::take).unwrap_or_default();
        Ok(tools.into_iter().map(|(_, tool)| tool).collect())
    }

    async fn call_tool(
        &self,
        thread: &ProviderThread,
        server: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, AdapterError> {
        let failed = "Codex MCP tool call failed.";
        let answer = self.shared().ask_app(thread, "mcpServer/tool/call", failed, |native| {
            json!({ "threadId": native, "server": server, "tool": tool, "arguments": arguments })
        });
        let mut answer = answer.await?;
        let mut result = Map::new();
        result.insert("content".into(), answer["content"].take());
        for key in ["structuredContent", "isError", "_meta"] {
            let kept = answer.as_object_mut().and_then(|it| it.shift_remove(key));
            if let Some(value) = kept
                && (key != "isError" || value == true)
            {
                result.insert(key.into(), value);
            }
        }
        Ok(result.into())
    }

    async fn read_resource(
        &self,
        thread: &ProviderThread,
        server: &str,
        uri: &str,
    ) -> Result<Value, AdapterError> {
        let failed = "Codex MCP resource read failed.";
        let answer = self.shared().ask_app(
            thread,
            "mcpServer/resource/read",
            failed,
            |native| json!({ "threadId": native, "server": server, "uri": uri }),
        );
        Ok(json!({ "contents": answer.await?["contents"].take() }))
    }
}
