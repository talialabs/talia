//! The sign-ins to MCP servers that the session's CLI runs itself
//! (`ClaudeAdapter.mcpSignIn`). The address a person pastes holds a code, so
//! nothing here logs it or repeats what the CLI says about it.

use async_trait::async_trait;
use serde_json::Value;
use talia_claude_cli::Query;
use talia_model::ProviderThread;
use talia_provider::{McpSignIn, McpSignInError, pasted_url};

use super::runtime::ClaudeSession;

fn refused(detail: impl Into<String>) -> McpSignInError {
    McpSignInError::Refused(detail.into())
}

/// Where the person approves, when the CLI says there is something to approve.
fn authorization_url(reply: &Value) -> Option<Option<String>> {
    let reply = reply.as_object()?;
    let url = match reply.get("authUrl") {
        None => None,
        Some(url) => Some(url.as_str()?),
    };
    let needed = match reply.get("requiresUserAction") {
        None => false,
        Some(needed) => needed.as_bool()?,
    };
    Some(url.filter(|_| needed).map(str::to_owned))
}

async fn reconnected(query: &Query, server: &str) -> Result<(), McpSignInError> {
    query.reconnect_mcp_server(server).await.map_err(|_| {
        refused(format!(
            "Signed in, but {server} didn't reconnect. Restart the agent session to use it."
        ))
    })
}

#[async_trait]
impl McpSignIn for ClaudeSession {
    async fn start(
        &self,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<Option<String>, McpSignInError> {
        let (query, _) = self.shared().live_query(thread)?;
        let failed = || refused(format!("Claude couldn't start the sign-in to {server}."));
        let reply = query.mcp_authenticate(server).await.map_err(|_| failed())?;
        authorization_url(&reply).ok_or_else(failed)
    }

    async fn complete(
        &self,
        thread: &ProviderThread,
        server: &str,
        callback_url: &str,
    ) -> Result<(), McpSignInError> {
        let (query, _) = self.shared().live_query(thread)?;
        let statuses = query
            .mcp_server_status()
            .await
            .map_err(|_| refused(format!("Claude couldn't finish the sign-in to {server}.")))?;
        // A browser on this machine may already have finished it on Claude's
        // own page.
        let status = statuses.iter().find(|status| status["name"] == server);
        if status.is_some_and(|status| status["status"] == "connected") {
            return Ok(());
        }
        let pasted = pasted_url(callback_url, "http").ok_or_else(|| {
            refused("That isn't an address. Paste the whole address from your browser.")
        })?;
        let taken = query.mcp_oauth_callback_url(server, pasted.as_str()).await;
        taken.map_err(|_| {
            refused(
                "Claude didn't accept that address. Paste the address your browser went to \
                 after you approved, or start again.",
            )
        })?;
        // The CLI reconnects after its own callback page, but not after a
        // pasted address.
        reconnected(&query, server).await
    }

    async fn reconnect(&self, thread: &ProviderThread, server: &str) -> Result<(), McpSignInError> {
        let (query, _) = self.shared().live_query(thread)?;
        reconnected(&query, server).await
    }
}
