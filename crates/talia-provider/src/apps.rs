//! MCP apps: what an app in a tool card asks of the agent that ran the tool, and
//! what it leaves for that agent's model.

use async_trait::async_trait;
use serde_json::Value;
use talia_model::{ProviderThread, ThreadId};

use crate::error::AdapterError;
use crate::input::AppContext;

/// `ProviderAdapterMcpApps`: the MCP servers of a live session, asked without
/// the model ([`crate::SessionRuntime::mcp_apps`]).
#[async_trait]
pub trait McpApps: Send + Sync {
    /// The server's tools as MCP lists them.
    async fn list_tools(
        &self,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<Vec<Value>, AdapterError>;
    /// The server's `CallToolResult`.
    async fn call_tool(
        &self,
        thread: &ProviderThread,
        server: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, AdapterError>;
    /// The server's `ReadResourceResult`.
    async fn read_resource(
        &self,
        thread: &ProviderThread,
        server: &str,
        uri: &str,
    ) -> Result<Value, AdapterError>;
}

/// The notes apps left for a thread's model (`McpAppModelContext.forProvider`),
/// which go with each turn and steer. `talia-mcp` provides it.
#[async_trait]
pub trait AppContextNotes: Send + Sync {
    /// None when they cannot be read.
    async fn for_provider(&self, thread_id: &ThreadId) -> Vec<AppContext>;
}
