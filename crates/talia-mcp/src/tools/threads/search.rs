//! `t3_thread_search` (`mcp/toolkits/thread/handlers.ts`): threads by title,
//! then message text.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::Want;
use talia_kernel::{ThreadHit, ThreadHitSource, ThreadSearch};
use talia_model::ProjectId;
use talia_prims::js;

use super::links::thread_link;
use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::{id_argument, text, unavailable};

pub(super) struct Search {
    pub services: Arc<Services>,
    pub search: Want<dyn ThreadSearch>,
}

#[async_trait]
impl Tool for Search {
    fn is_available(&self) -> bool {
        self.search.get().is_some() && self.services.reads.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.search(&call.caller, &call.arguments).await
    }
}

fn found(environment: &str, hit: ThreadHit) -> Value {
    let link = thread_link(environment, hit.thread_id.as_str(), &hit.title);
    let mut row = json!({
        "threadId": hit.thread_id,
        "projectId": hit.project_id,
        "title": hit.title,
        "link": link,
    });
    match hit.source {
        ThreadHitSource::Title => row["source"] = json!("title"),
        ThreadHitSource::Message {
            from_user,
            snippet,
            message_created_at,
        } => {
            row["source"] = json!(if from_user { "user" } else { "assistant" });
            row["snippet"] = json!(snippet);
            row["messageCreatedAt"] = json!(message_created_at);
        }
    }
    row
}

impl Search {
    async fn search(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        services.only_here(arguments).await?;
        let calling = services.caller(caller).await?;
        let _turn = services.history_read().await?;
        let search = self.search.get();
        let search = search.ok_or_else(|| unavailable("no thread search"))?;
        let query = arguments.get("query").and_then(Value::as_str);
        let query = js::trim(query.unwrap_or_default());
        let limit = arguments.get("limit").and_then(Value::as_u64);
        let project = id_argument(arguments, "projectId")
            .or_else(|| text(&calling.shell, "projectId"))
            .map(ProjectId::new)
            .transpose()
            .map_err(unavailable)?;
        let hits = search.search_threads(query, limit, project.as_ref()).await;
        let hits = hits.map_err(unavailable)?;
        let environment = services.environment_id().await?;
        let matches: Vec<Value> = hits
            .into_iter()
            .map(|hit| found(environment, hit))
            .collect();
        let result = json!({
            "currentThreadId": caller.grant.thread_id,
            "matches": matches,
        });
        Ok(output("t3_thread_search", &result))
    }
}
