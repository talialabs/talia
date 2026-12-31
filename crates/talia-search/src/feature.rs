//! The methods and the service this crate adds to the server (`ws.ts` 3698).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{
    ConfigParts, Feature, FixedConfig, Need, Registry, RpcError, RpcRequest, RpcSink, Streaming,
    Want,
};
use talia_contracts::{
    OrchestrationThreadSearchMatch, OrchestrationThreadSearchSource,
    OrchestrationV2SearchThreadInput, OrchestrationV2SearchThreadsInput,
};
use talia_kernel::{
    Cause, Env, ProviderSnapshots, ThreadHit, ThreadHitSource, ThreadSearch, ThreadShells, cause,
};
use talia_model::{MessageId, ProjectId, ThreadId};
use talia_store::Store;
use tokio::sync::{Semaphore, mpsc};

use crate::find::thread::{self, Kept};
use crate::kept::Older;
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
/// The most UTF-16 units find's query may have.
const FIND_QUERY_LENGTH: usize = 200;

/// The services, which exist once every feature has registered.
#[derive(Clone)]
struct Services {
    store: Need<Store>,
    env: Need<Env>,
    shells: Want<dyn ThreadShells>,
    providers: Want<dyn ProviderSnapshots>,
    turns: Arc<Semaphore>,
    /// What the last finds leave for the next one.
    kept: Kept,
    /// The older settled threads the last letter scored.
    older: Older,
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

/// What find can fail with: the orchestrator's error around the store's.
fn find_failed(thread_id: &ThreadId, error: &SearchError) -> RpcError {
    tracing::warn!(%error, "find in a thread failed");
    let missing = matches!(
        error,
        SearchError::NoThread | SearchError::Timeline(talia_timeline::Error::NotFound(_))
    );
    let store = match missing {
        true => json!({
            "name": "ProjectionStoreThreadNotFoundError",
            "message": format!("No orchestration projection exists for thread {thread_id}."),
        }),
        false => json!({
            "name": "ProjectionStoreReadError",
            "message": format!("Failed to read orchestration projection for thread {thread_id}."),
        }),
    };
    RpcError::Fail(json!({
        "_tag": "OrchestrationV2SearchThreadError",
        "cause": {
            "name": "OrchestratorProjectionError",
            "message": format!("Failed to load orchestration projection for thread {thread_id}."),
            "cause": store,
        },
    }))
}

impl Services {
    /// `searchThreadStream`: hands over each result as it is known. Dropped
    /// with the call, which stops the reading and the scan.
    async fn find(&self, payload: Value, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input: OrchestrationV2SearchThreadInput =
            serde_json::from_value(payload).map_err(|error| RpcError::Die(error.to_string()))?;
        if js::len(input.query.as_str()) > FIND_QUERY_LENGTH {
            return Err(RpcError::Die(
                "query must be at most 200 characters".to_owned(),
            ));
        }
        let guard = CancelOnDrop::default();
        let providers = self
            .providers
            .get()
            .map(|providers| providers.current())
            .unwrap_or_default();
        let thread_id = input.thread_id.clone();
        let input = Arc::new(input);
        let loaded = {
            let (input, kept) = (input.clone(), self.kept.clone());
            self.reader()
                .read(&guard.token(), move |conn| {
                    thread::load(conn, &input, &providers, &kept)
                })
                .await
                .map_err(|error| find_failed(&thread_id, &error))?
        };
        let (found, mut results) = mpsc::channel(2);
        let kept = self.kept.clone();
        // Rendering Markdown is work for the blocking pool.
        let scan = tokio::task::spawn_blocking(move || {
            thread::scan(
                loaded,
                &input,
                &kept,
                || found.is_closed(),
                |result| {
                    // Nobody is listening once the send fails.
                    let _ = found.blocking_send(result);
                },
            )
        });
        while let Some(result) = results.recv().await {
            let value = serde_json::to_value(result)
                .map_err(|error| find_failed(&thread_id, &error.into()))?;
            sink.send(vec![value])
                .await
                .map_err(|_| RpcError::Interrupted)?;
        }
        scan.await
            .map_err(|error| RpcError::Die(error.to_string()))?
            .map_err(|error| find_failed(&thread_id, &error))
    }

    /// `searchThread`: the last of what the stream would say.
    async fn find_rpc(self, request: RpcRequest) -> Result<Value, RpcError> {
        let mut results: Vec<Value> = Vec::new();
        self.find(request.payload, &mut results).await?;
        results
            .pop()
            .ok_or_else(|| RpcError::Die("find answered nothing".to_owned()))
    }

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
        let ids = titles::older_settled(&reader, &self.older, cancelled, self.now(), search)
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

struct FindStream(Services);

#[async_trait]
impl Streaming for FindStream {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        self.0.find(request.payload, sink).await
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
            providers: app.wants::<dyn ProviderSnapshots>(),
            turns: read::turns(),
            kept: Kept::default(),
            older: Older::default(),
        };
        app.provides::<dyn ThreadSearch>(Arc::new(services.clone()));
        let found = services.clone();
        app.unary("orchestration.searchThread", move |request: RpcRequest| {
            found.clone().find_rpc(request)
        });
        app.stream(
            "orchestration.searchThreadStream",
            FindStream(services.clone()),
        );
        app.unary("orchestration.searchThreads", move |request: RpcRequest| {
            services.clone().search_threads_rpc(request)
        });
        // What makes the web app ask the server for its find.
        let flags = [
            "threadFind",
            "threadFindProgressive",
            "threadFindServerSkills",
        ];
        app.slot::<ConfigParts>()
            .0
            .push(Arc::new(FixedConfig::flags(&flags)));
    }
}
