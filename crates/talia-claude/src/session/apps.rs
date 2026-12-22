//! What the apps of a session ask its CLI, and the capture of an app when a
//! call's result arrives.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use talia_claude_cli::Query;
use talia_model::ProviderThread;
use talia_provider::{AdapterError, McpApps};
use talia_timeline::claude_tool_name;

use super::runtime::ClaudeSession;
use super::{Shared, native_id};
use crate::adapter::{driver, protocol};
use crate::apps::{self, Source, Stored};

/// A slow read delays only this session's stream, and only this long.
const CAPTURE: Duration = Duration::from_secs(20);

impl Shared {
    /// Before the result of a call is handled: keeps its app, if its tool has
    /// one. Without one the call is a plain tool row.
    pub(super) async fn capture_app(&self, process: super::ProcessId, id: &str, name: &str) {
        let live = {
            let state = self.lock();
            let live = state.live.as_ref();
            live.filter(|live| live.process == process && live.serves_apps)
                .map(|live| (live.query.clone(), live.thread.clone()))
        };
        let Some((query, thread)) = live else {
            return;
        };
        let host = &self.adapter.host;
        let capture = async {
            let statuses = query.mcp_server_status().await?;
            let Some((server, tool)) = apps::find_tool(&statuses, name) else {
                return Ok(None);
            };
            let Some(uri) = apps::resource_uri(tool.get("_meta")) else {
                return Ok(None);
            };
            let read = query.read_mcp_resource(server, uri).await?;
            let (dir, uuid) = (host.attachments_dir.clone(), host.env.uuids.v4());
            let (server, uri) = (server.to_owned(), uri.to_owned());
            let tool = tool["name"].as_str().unwrap_or_default().to_owned();
            // Writing goes on when the time runs out, and then nobody takes
            // the document.
            let stored = tokio::task::spawn_blocking(move || {
                let source = Source {
                    thread: &thread,
                    server: &server,
                    tool: &tool,
                    uri: &uri,
                };
                let contents = read["contents"].as_array()?;
                let reference = apps::snapshot(&dir, &uuid, &source, contents)?;
                Some(Stored::new(&dir, reference))
            });
            let stored = stored.await.ok().flatten();
            Ok::<_, talia_claude_cli::Error>(stored.and_then(Stored::take))
        };
        match talia_prims::clock::timeout(&*host.env.clock, CAPTURE, capture).await {
            Some(Ok(Some(reference))) => {
                self.lock().events.app_captured(id.to_owned(), reference);
            }
            Some(Ok(None)) => {}
            Some(Err(error)) => tracing::warn!(%error, "could not capture an MCP app"),
            None => tracing::warn!("capturing an MCP app took too long"),
        }
    }

    /// The live CLI that ran the thread's tools. A request of an app never
    /// starts one.
    fn app_query(&self, thread: &ProviderThread) -> Result<Query, AdapterError> {
        let (query, serves_apps) = self.live_query(thread)?;
        if !serves_apps {
            return Err(protocol("This Claude process does not support MCP Apps."));
        }
        Ok(query)
    }

    /// The thread's live CLI (`liveQueryForThread`), and whether it serves
    /// apps. Nothing asked of it starts one.
    pub(super) fn live_query(
        &self,
        thread: &ProviderThread,
    ) -> Result<(Query, bool), AdapterError> {
        let state = self.lock();
        let native = native_id(thread).map(|native| state.events.native_thread_id(native));
        let live = state.live.as_ref();
        let live = live.filter(|live| !live.stopping && Some(live.native.as_str()) == native);
        let live = live.ok_or_else(|| AdapterError::SessionStopped { driver: driver() })?;
        Ok((live.query.clone(), live.serves_apps))
    }

    /// The CLI and the status of its servers, when `server`'s tools have names
    /// of their own: servers can connect after a capture, and a forged
    /// reference can name one that collides.
    async fn app_servers(
        &self,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<(Query, Vec<Value>), AdapterError> {
        let query = self.app_query(thread)?;
        let statuses = query.mcp_server_status().await;
        let statuses = statuses.map_err(|_| protocol("Failed to list Claude MCP tools."))?;
        if apps::prefix_overlaps(&statuses, server) {
            return Err(protocol(
                "Another MCP server's tool names overlap this app's server.",
            ));
        }
        Ok((query, statuses))
    }
}

/// The tools a status lists for the server.
fn tools_of<'a>(statuses: &'a [Value], server: &str) -> impl Iterator<Item = &'a Value> {
    let status = statuses.iter().find(|status| status["name"] == server);
    let tools = status.and_then(|status| status["tools"].as_array());
    tools.into_iter().flatten()
}

#[async_trait]
impl McpApps for ClaudeSession {
    async fn list_tools(
        &self,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<Vec<Value>, AdapterError> {
        let (query, statuses) = self.shared().app_servers(thread, server).await?;
        let answer = query.list_permission_rules().await.ok();
        let rules = answer.as_ref().and_then(apps::rules_of);
        let tools = tools_of(&statuses, server);
        Ok(tools.map(|tool| apps::for_apps(tool, rules)).collect())
    }

    async fn call_tool(
        &self,
        thread: &ProviderThread,
        server: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, AdapterError> {
        let (query, statuses) = self.shared().app_servers(thread, server).await?;
        let called = claude_tool_name(server, tool);
        // `refresh.weather` and `refresh_weather` reach Claude as one name, so
        // the checked tool may not be the one run.
        let same = tools_of(&statuses, server).filter(|other| {
            let name = other["name"].as_str();
            name.is_some_and(|name| claude_tool_name(server, name) == called)
        });
        if same.count() > 1 {
            return Err(protocol(
                "Another tool on this MCP server has the same Claude tool name.",
            ));
        }
        // `mcp_call` skips Claude's permission check, so its deny rules are
        // applied here.
        let answer = query.list_permission_rules().await.ok();
        let Some(rules) = answer.as_ref().and_then(apps::rules_of) else {
            return Err(protocol(format!(
                "Claude's permission rules could not be read, so {called} was not called."
            )));
        };
        if apps::rules_may_cover(rules, &["deny"]) {
            return Err(protocol(format!(
                "A Claude deny rule may cover {called}, so it was not called."
            )));
        }
        let result = query.mcp_call(&called, arguments).await;
        let result = result.map_err(|_| protocol("Claude MCP tool call failed."))?;
        Ok(talia_claude_events::call_tool_result(&result))
    }

    async fn read_resource(
        &self,
        thread: &ProviderThread,
        server: &str,
        uri: &str,
    ) -> Result<Value, AdapterError> {
        let (query, _) = self.shared().app_servers(thread, server).await?;
        let read = query.read_mcp_resource(server, uri).await;
        read.map_err(|_| protocol("Claude MCP resource read failed."))
    }
}
