//! The methods and the service this crate adds to the server (`ws.ts` 3698).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Feature, Need, Registry, RpcError, RpcRequest, Want};
use talia_contracts::{
    OrchestrationThreadSearchMatch, OrchestrationThreadSearchSource,
    OrchestrationV2SearchThreadsInput,
};
use talia_kernel::{Cause, Env, ThreadHit, ThreadHitSource, ThreadSearch, ThreadShells, cause};
use talia_model::{MessageId, ProjectId, ThreadId};
use talia_store::Store;
use tokio::sync::Semaphore;

use crate::messages::{self, MessageHit};
use crate::read::{self, CancelOnDrop, Cancelled, Reader};
use crate::subjects::OlderSettled;
use crate::titles::{self, Hit, OlderSearch};
use crate::{SearchError, js};

/// The bounds of `OrchestrationSearchThreadsInput`, the query's in UTF-16
/// units.
const QUERY_LENGTH: std::ops::RangeInclusive<usize> = 2..=200;
const LIMIT: std::ops::RangeInclusive<u64> = 1..=50;
const DEFAULT_LIMIT: usize = 50;

/// The services, which exist once every feature has registered.
#[derive(Clone)]
struct Services {
    store: Need<Store>,
    env: Need<Env>,
    shells: Want<dyn ThreadShells>,
    turns: Arc<Semaphore>,
}

impl Services {
    fn reader(&self) -> Reader {
        Reader::new(self.store.get().as_ref().clone(), self.turns.clone())
    }

    fn now(&self) -> i64 {
        self.env.get().clock.now_millis()
    }
}

fn message_match(hit: MessageHit) -> Result<OrchestrationThreadSearchMatch, SearchError> {
    let blank = |_| SearchError::Decode("a message hit has a blank id".to_owned());
    Ok(OrchestrationThreadSearchMatch {
        thread_id: ThreadId::new(hit.thread_id).map_err(blank)?,
        project_id: ProjectId::new(hit.project_id).map_err(blank)?,
        source: match hit.from_user {
            true => OrchestrationThreadSearchSource::User,
            false => OrchestrationThreadSearchSource::Assistant,
        },
        snippet: hit.snippet,
        message_created_at: hit.created_at,
        quality: Some(hit.quality.into()),
        hits: i64::try_from(hit.hits).ok(),
        message_id: Some(MessageId::new(hit.message_id).map_err(blank)?),
    })
}

/// What a client's search can fail with.
fn failed(error: &SearchError) -> RpcError {
    tracing::warn!(%error, "thread search failed");
    let operation = match error {
        SearchError::Decode(_) => "decode",
        _ => "query",
    };
    RpcError::Fail(json!({
        "_tag": "OrchestrationSearchThreadsError",
        "message": "Failed to search threads",
        "cause": {
            "name": "ThreadSearchError",
            "message": format!("Thread search {operation} failed."),
        },
    }))
}

impl Services {
    /// `searchThreadsWithOlderSettledRows`: message hits and, when asked, the
    /// rows of the older settled matches a shell may not hold.
    async fn client_search(
        &self,
        input: OrchestrationV2SearchThreadsInput,
        cancelled: &Cancelled,
    ) -> Result<Value, RpcError> {
        let query = input.query.as_str().to_owned();
        let project_ids: Option<Vec<String>> = input
            .project_ids
            .map(|ids| ids.iter().map(ToString::to_string).collect());
        let reader = self.reader();
        let hits = match input.titles_only {
            Some(true) => Vec::new(),
            _ => {
                let request = messages::Request {
                    query: query.clone(),
                    limit: input.limit.map_or(DEFAULT_LIMIT, |limit| limit as usize),
                    project_ids: project_ids.clone(),
                    excluded_thread_ids: Vec::new(),
                    picks: true,
                };
                messages::search(&reader, cancelled, self.now(), request)
                    .await
                    .map_err(|error| failed(&error))?
            }
        };
        let message_thread_ids = hits.iter().map(|hit| hit.thread_id.clone()).collect();
        let matches = hits
            .into_iter()
            .map(message_match)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| failed(&error))?;
        let mut body = Map::new();
        let matches = serde_json::to_value(matches).map_err(|error| failed(&error.into()))?;
        body.insert("matches".to_owned(), matches);
        let Some(before) = input.older_settled_before else {
            return Ok(Value::Object(body));
        };
        let project_ids = project_ids
            .as_ref()
            .map(talia_json::to_string)
            .transpose()
            .map_err(|error| failed(&error.into()))?;
        // Ranked before the rows are read, so scoring never delays them.
        let search = OlderSearch {
            query,
            older: OlderSettled {
                before,
                project_ids,
            },
            environment_label: input.environment_label,
            message_thread_ids,
        };
        let ids = titles::older_settled(&reader, cancelled, self.now(), search)
            .await
            .map_err(|error| failed(&error))?;
        let ids = ids
            .into_iter()
            .map(ThreadId::new)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| failed(&SearchError::Decode("a thread has a blank id".to_owned())))?;
        let shells = self
            .shells
            .get()
            .ok_or_else(|| failed(&SearchError::Decode("no thread rows".to_owned())))?;
        let (threads, sequence) = shells
            .listed_rows(&ids)
            .await
            .map_err(|error| failed(&SearchError::Decode(error.to_string())))?;
        body.insert("snapshotSequence".to_owned(), sequence.into());
        body.insert("threads".to_owned(), threads.into());
        Ok(Value::Object(body))
    }

    async fn search_threads_rpc(self, request: RpcRequest) -> Result<Value, RpcError> {
        let input: OrchestrationV2SearchThreadsInput = serde_json::from_value(request.payload)
            .map_err(|error| RpcError::Die(error.to_string()))?;
        if !QUERY_LENGTH.contains(&js::len(input.query.as_str())) {
            return Err(RpcError::Die(
                "query must be 2 to 200 characters".to_owned(),
            ));
        }
        if input.limit.is_some_and(|limit| !LIMIT.contains(&limit)) {
            return Err(RpcError::Die("limit must be 1 to 50".to_owned()));
        }
        // Dropped with this call when the client gives it up.
        let guard = CancelOnDrop::default();
        self.client_search(input, &guard.token()).await
    }
}

#[async_trait]
impl ThreadSearch for Services {
    async fn search_threads(
        &self,
        query: &str,
        limit: Option<u64>,
        project_id: Option<&ProjectId>,
    ) -> Result<Vec<ThreadHit>, Cause> {
        let guard = CancelOnDrop::default();
        let project_id = project_id.map(ToString::to_string);
        let hits = titles::search_threads(
            &self.reader(),
            &guard.token(),
            self.now(),
            query,
            limit.map(|limit| limit as usize),
            project_id.as_deref(),
        )
        .await
        .map_err(cause)?;
        hits.into_iter()
            .map(|hit| {
                let (thread_id, project_id, title, source) = match hit {
                    Hit::Title {
                        thread_id,
                        project_id,
                        title,
                    } => (thread_id, project_id, title, ThreadHitSource::Title),
                    Hit::Message { hit, title } => {
                        let source = ThreadHitSource::Message {
                            from_user: hit.from_user,
                            snippet: hit.snippet,
                            message_created_at: hit.created_at,
                        };
                        (hit.thread_id, hit.project_id, title, source)
                    }
                };
                Ok(ThreadHit {
                    thread_id: ThreadId::new(thread_id).map_err(cause)?,
                    project_id: ProjectId::new(project_id).map_err(cause)?,
                    title,
                    source,
                })
            })
            .collect()
    }
}

/// Thread search, for clients and for agents.
pub struct SearchFeature;

impl Feature for SearchFeature {
    fn name(&self) -> &'static str {
        "search"
    }

    fn register(&self, app: &mut Registry) {
        let services = Services {
            store: app.needs::<Store>(),
            env: app.needs::<Env>(),
            shells: app.wants::<dyn ThreadShells>(),
            turns: read::turns(),
        };
        app.provides::<dyn ThreadSearch>(Arc::new(services.clone()));
        app.unary("orchestration.searchThreads", move |request: RpcRequest| {
            services.clone().search_threads_rpc(request)
        });
    }
}
