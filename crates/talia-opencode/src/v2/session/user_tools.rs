//! What the user adds to a session: their MCP servers, and the skills a
//! message names (`prepareUserMcp`, `skillsMentioned`, `v2/adapter.ts`).

use std::collections::HashSet;

use futures_util::future::join_all;
use hyper::Method;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_claude::mcp::variables;
use talia_contracts::McpServerTransport;
use talia_prims::timeout;
use talia_provider::McpServer;

use super::{INVENTORY, Shared, TOOLS_SETTLE, encoded};
use crate::v2::api::Failure;
use crate::version;

/// What a thread's own registrations of the user's servers begin with. OpenCode
/// shares them among the sessions of a folder, so each thread has its own.
fn prefix(thread: &str) -> String {
    let digest = Sha256::digest(thread.as_bytes());
    let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("t3u-{hex}")
}

/// The names `thread` registers `servers` under.
pub(super) fn registered_names(thread: &str, servers: &[McpServer]) -> Vec<String> {
    let prefix = prefix(thread);
    let name = |server: &McpServer| format!("{prefix}-{}", server.name);
    servers.iter().map(name).collect()
}

fn config(transport: &McpServerTransport) -> Value {
    match transport {
        McpServerTransport::McpStdioTransport(stdio) => {
            let command: Vec<Value> = std::iter::once(json!(stdio.command))
                .chain(stdio.args.iter().map(|arg| json!(arg)))
                .collect();
            json!({
                "type": "local",
                "command": command,
                "environment": variables(&stdio.env),
            })
        }
        McpServerTransport::McpHttpTransport(http) => json!({
            "type": "remote",
            "url": http.url,
            "headers": variables(&http.headers),
        }),
    }
}

fn mcp_path(name: &str, directory: &str) -> String {
    format!(
        "/api/experimental/mcp/{}?location%5Bdirectory%5D={}",
        encoded(name),
        encoded(directory)
    )
}

impl Shared {
    /// Whether OpenCode no longer has the server: it forgets those it was given
    /// when it restarts or lets go of a folder.
    pub(super) async fn remove_mcp(&self, name: &str, directory: &str) -> bool {
        let path = mcp_path(name, directory);
        let remove = self.call(Method::DELETE, &path, None);
        let removed = match timeout(&*self.instance.host.env.clock, INVENTORY, remove).await {
            Some(Ok(_)) => true,
            Some(Err(Failure::Refused { body, .. })) => body["_tag"] == "McpServerNotFoundError",
            _ => false,
        };
        if !removed {
            tracing::warn!(
                server = name,
                "could not remove an MCP server from OpenCode"
            );
        }
        removed
    }

    /// Registers the thread's servers for each turn, as OpenCode drops them with
    /// an idle folder, and removes those the settings no longer give it. One
    /// that OpenCode refuses does not stop the turn. They need not reach talia,
    /// so a server somebody else runs gets them too.
    pub(super) async fn prepare_user_mcp(
        &self,
        native: &str,
        app_thread: &str,
        directory: &str,
        servers: &[McpServer],
    ) {
        let held = {
            let state = self.lock();
            let thread = state.threads.get(native);
            thread.map(|it| it.user_mcp.clone()).unwrap_or_default()
        };
        if servers.is_empty() && held.is_empty() {
            return;
        }
        let names = registered_names(app_thread, servers);
        let wanted: HashSet<&str> = names.iter().map(String::as_str).collect();
        // One that could not be removed stays, for the next turn or the close.
        let kept = join_all(held.into_iter().map(|(name, at)| {
            let stays = at == directory && wanted.contains(name.as_str());
            async move {
                let gone = !stays && self.remove_mcp(&name, &at).await;
                (!gone).then_some((name, at))
            }
        }))
        .await;
        let mut held: Vec<(String, String)> = kept.into_iter().flatten().collect();
        let mut fresh = false;
        for name in &names {
            if !held.iter().any(|(it, at)| it == name && at == directory) {
                held.push((name.clone(), directory.to_owned()));
                fresh = true;
            }
        }
        // Kept before the add, so that one cut short is removed too.
        if let Some(thread) = self.lock().threads.get_mut(native) {
            thread.user_mcp = held;
        }
        let clock = &*self.instance.host.env.clock;
        join_all(names.iter().zip(servers).map(|(name, server)| async move {
            let body = json!({ "config": config(&server.transport) });
            let path = mcp_path(name, directory);
            let add = self.call(Method::PUT, &path, Some(body));
            if !matches!(timeout(clock, INVENTORY, add).await, Some(Ok(_))) {
                // Not the answer: it may quote a header.
                tracing::warn!(server = %server.name, "could not add an MCP server to OpenCode");
            }
        }))
        .await;
        let probed = self.instance.probed_version().unwrap_or_default();
        if fresh && version::slow_tools(&probed) {
            clock.sleep(TOOLS_SETTLE).await;
        }
    }

    /// The skills `text` names that OpenCode has in `directory`. A folder it is
    /// still reading lists none or some of them; it answers its models once it
    /// has, so they are asked for and the skills read again.
    pub(super) async fn skills_mentioned(&self, directory: &str, text: &str) -> Vec<Value> {
        let mentions = talia_claude::skills::mentioned(text);
        if mentions.is_empty() {
            return Vec::new();
        }
        let mut known = self.skills_of(directory).await;
        if mentions.iter().any(|name| !known.contains(*name)) {
            let api = self.api();
            let read = api.list("/api/model", Some(directory));
            let _ = timeout(&*self.instance.host.env.clock, INVENTORY, read).await;
            known.extend(self.skills_of(directory).await);
        }
        let known = mentions.into_iter().filter(|name| known.contains(*name));
        known.map(|name| json!({ "id": name })).collect()
    }

    async fn skills_of(&self, directory: &str) -> HashSet<String> {
        let api = self.api();
        let read = api.list("/api/skill", Some(directory));
        let read = timeout(&*self.instance.host.env.clock, INVENTORY, read).await;
        let listed = read.and_then(Result::ok).unwrap_or_default();
        let id = |skill: &Value| skill["id"].as_str().map(str::to_owned);
        listed.iter().filter_map(id).collect()
    }
}
