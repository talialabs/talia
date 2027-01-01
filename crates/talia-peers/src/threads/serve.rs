//! `/api/links/thread/`: a thread as its owner's own client sees it
//! (`linkThreadHttp.ts`). Every access level may read.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use futures_util::stream;
use serde_json::{Value, json};
use talia_app::{
    Need, Registry, RpcRequest, RpcSink, SinkClosed, Streaming as _, Unary as _, Want,
};
use talia_auth::{LinkSessions, LinkedCaller};
use talia_kernel::{Env, EventSink, LegacyTranscripts};
use talia_model::ThreadId;
use talia_store::Store;
use talia_thread_stream::{GetTurnItem, ThreadStream};
use talia_timeline::WireOptions;
use talia_timeline::history::{HistoryRequest, history_page};
use talia_timeline::paging::Cursor;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{EXPIRES_AT, HISTORY, ITEM, STREAM, snapshot_hash};

/// How soon an open stream ends after its link was revoked.
const RECHECK: Duration = Duration::from_secs(30);
/// Proxies close a stream that is silent for longer than about 100 seconds.
const HEARTBEAT: Duration = Duration::from_secs(20);

pub(crate) struct Serve {
    env: Need<Env>,
    sessions: Need<dyn LinkSessions>,
    store: Need<Store>,
    sink: Need<dyn EventSink>,
    item: Need<GetTurnItem>,
    transcripts: Want<dyn LegacyTranscripts>,
}

struct Admitted {
    thread: ThreadId,
    query: HashMap<String, String>,
    caller: LinkedCaller,
}

fn no_store(response: &mut Response) {
    let value = HeaderValue::from_static("no-store");
    response.headers_mut().insert(header::CACHE_CONTROL, value);
}

fn json_answer(status: StatusCode, body: &Value) -> Response {
    let kind = [(header::CONTENT_TYPE, "application/json")];
    let mut response = (status, kind, talia_json::stringify(body)).into_response();
    no_store(&mut response);
    response
}

fn refusal(status: u16, error: &str) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    json_answer(status, &json!({ "error": error }))
}

fn unread() -> Response {
    refusal(500, "thread_read_failed")
}

impl Admitted {
    fn flag(&self, name: &str) -> bool {
        self.query.get(name).is_some_and(|value| value == "1")
    }

    fn answer(&self, mut response: Response) -> Response {
        let at = talia_prims::DateTimeUtc::to_string(&self.caller.expires_at);
        if let Ok(at) = HeaderValue::from_str(&at) {
            let name = HeaderName::from_static(EXPIRES_AT);
            response.headers_mut().insert(name, at);
        }
        response
    }
}

/// `URLSearchParams.get`: the first of a name.
fn query_of(parts: &Parts) -> HashMap<String, String> {
    let mut query = HashMap::new();
    let given = parts.uri.query().unwrap_or_default().as_bytes();
    for (name, value) in url::form_urlencoded::parse(given) {
        query
            .entry(name.into_owned())
            .or_insert_with(|| value.into_owned());
    }
    query
}

impl Serve {
    pub(crate) fn new(app: &mut Registry) -> Self {
        Self {
            env: app.needs(),
            sessions: app.needs(),
            store: app.needs(),
            sink: app.needs(),
            item: app.needs(),
            transcripts: app.wants(),
        }
    }

    /// Lets the bearer of a link in, as `/mcp` does, and nobody else: no page
    /// of a browser and no client of this environment.
    async fn admit(&self, parts: &Parts) -> Result<Admitted, Response> {
        if parts.headers.contains_key(header::ORIGIN) {
            return Err(refusal(403, "origin_not_allowed"));
        }
        let client = self.sessions.get().authenticate_mcp(parts).await;
        let client = client.map_err(|_| refusal(401, "unauthorized"))?;
        if !client.linked {
            return Err(refusal(403, "not_a_link_session"));
        }
        let caller = client.caller;
        let query = query_of(parts);
        let thread = query.get("thread").filter(|id| !id.is_empty());
        let thread = thread.ok_or_else(|| refusal(400, "invalid_request"))?;
        let missing = || refusal(404, "thread_not_found");
        let thread = ThreadId::new(thread.clone()).map_err(|_| missing())?;
        let id = thread.clone();
        let read = self
            .store
            .get()
            .read(move |conn| talia_timeline::thread_record(conn, &id));
        match read.await {
            Ok(found) if found.deleted_at.is_none() => Ok(Admitted {
                thread,
                query,
                caller,
            }),
            Ok(_) | Err(talia_timeline::Error::NotFound(_)) => Err(missing()),
            Err(_) => Err(unread()),
        }
    }

    /// The owner's own subscription with a bounded snapshot.
    async fn stream(self: Arc<Self>, parts: Parts) -> Result<Response, Response> {
        let admitted = self.admit(&parts).await?;
        let mut payload = json!({
            "threadId": admitted.thread.as_str(), "acceptBoundedSnapshot": true,
        });
        for (name, accepts) in [
            ("compactTurnItems", "acceptCompactTurnItems"),
            ("dedupeBodies", "acceptDedupedBodies"),
            ("compactIds", "acceptCompactIds"),
            ("textDeltas", "acceptTextDeltas"),
            ("compactItemBodies", "acceptCompactItemBodies"),
        ] {
            if admitted.flag(name) {
                payload[accepts] = true.into();
            }
        }
        let request = RpcRequest::local("orchestration.subscribeThread", payload);
        let ended = request.cancelled.clone();
        let held = admitted.query.get("ifSnapshotMatches");
        let (sender, mut receiver) = mpsc::channel(16);
        let mut sink = Lines {
            sender: sender.clone(),
            held: held.filter(|hash| !hash.is_empty()).cloned(),
        };
        let subscription = ThreadStream {
            store: self.store.clone(),
            sink: self.sink.clone(),
            transcripts: self.transcripts.clone(),
            // The other machine has no place in this log: it is sent all of the thread each time.
            runs: Want::absent(),
        };
        // A failed read ends the answer; the other side says so and asks again.
        tokio::spawn(async move {
            let _ = subscription.run(request, &mut sink).await;
        });
        let first = receiver.recv().await;
        let first = first.ok_or_else(|| {
            ended.cancel();
            unread()
        })?;
        tokio::spawn(Arc::clone(&self).watch(parts, sender, ended.clone()));
        let guard = ended.drop_guard();
        let lines = stream::unfold(
            (Some(first), receiver, guard),
            |(first, mut receiver, guard)| async move {
                let line = match first {
                    Some(line) => line,
                    None => receiver.recv().await?,
                };
                Some((Ok::<_, Infallible>(line), (None, receiver, guard)))
            },
        );
        let headers = [
            (header::CONTENT_TYPE, "text/event-stream"),
            // `no-transform` keeps a compressing proxy from holding it back.
            (header::CACHE_CONTROL, "no-store, no-transform"),
            (HeaderName::from_static("x-accel-buffering"), "no"),
        ];
        let response = (headers, Body::from_stream(lines)).into_response();
        Ok(admitted.answer(response))
    }

    /// Keeps the line open and ends it soon after the link was revoked.
    async fn watch(
        self: Arc<Self>,
        parts: Parts,
        sender: mpsc::Sender<Bytes>,
        ended: CancellationToken,
    ) {
        let clock = Arc::clone(&self.env.get().clock);
        let heartbeat = async {
            loop {
                clock.sleep(HEARTBEAT).await;
                if sender
                    .send(Bytes::from_static(b": ping\n\n"))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        };
        let revoked = async {
            loop {
                clock.sleep(RECHECK).await;
                if self.sessions.get().authenticate(&parts).await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            () = ended.cancelled() => {}
            () = heartbeat => {}
            () = revoked => {}
        }
        ended.cancel();
    }

    async fn history(self: Arc<Self>, parts: Parts) -> Result<Response, Response> {
        let admitted = self.admit(&parts).await?;
        let cursor = admitted.query.get("cursor").filter(|text| !text.is_empty());
        let cursor = cursor.ok_or_else(|| refusal(400, "invalid_request"))?;
        let request = HistoryRequest {
            cursor: Cursor::decode(cursor).map_err(|_| unread())?,
            through_entry_id: None,
            through_start: false,
            conversation_only: false,
            detach: false,
            work: talia_timeline::Work::Whole,
        };
        let wire = WireOptions {
            compact_ids: admitted.flag("compactIds"),
            // Only talia's relay asks for it.
            compact_item_bodies: admitted.flag("compactItemBodies"),
            ..WireOptions::default()
        };
        let id = admitted.thread.clone();
        let read = self
            .store
            .get()
            .read(move |conn| history_page(conn, &id, &request, wire));
        let page = read.await.map_err(|_| unread())?;
        Ok(admitted.answer(json_answer(StatusCode::OK, &Value::Object(page))))
    }

    async fn item(self: Arc<Self>, parts: Parts) -> Result<Response, Response> {
        let admitted = self.admit(&parts).await?;
        let item = admitted.query.get("item").filter(|id| !id.is_empty());
        let item = item.ok_or_else(|| refusal(400, "invalid_request"))?;
        let payload = json!({ "threadId": admitted.thread.as_str(), "itemId": item });
        let request = RpcRequest::local("orchestration.getTurnItem", payload);
        let found = self.item.get().call(request).await;
        let found = found.map_err(|_| unread())?;
        Ok(admitted.answer(json_answer(StatusCode::OK, &found)))
    }

    pub(crate) fn add_routes(app: &mut Registry) {
        app.slot::<talia_app::EnvironmentCapabilities>()
            .announce(&["linkThreadStream"]);
        let serve = Arc::new(Self::new(app));
        let with = Arc::clone(&serve);
        let stream = get(move |parts: Parts| settled(Arc::clone(&with).stream(parts)));
        let with = Arc::clone(&serve);
        let history = get(move |parts: Parts| settled(Arc::clone(&with).history(parts)));
        let item = get(move |parts: Parts| settled(Arc::clone(&serve).item(parts)));
        app.http(Method::GET, STREAM, stream);
        app.http(Method::GET, HISTORY, history);
        app.http(Method::GET, ITEM, item);
    }
}

async fn settled(answer: impl Future<Output = Result<Response, Response>>) -> Response {
    answer.await.unwrap_or_else(|refusal| refusal)
}

/// Writes the items as server-sent events.
struct Lines {
    sender: mpsc::Sender<Bytes>,
    /// The snapshot the other side still has.
    held: Option<String>,
}

#[async_trait]
impl RpcSink for Lines {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            let mut json = talia_json::stringify(&item);
            if item["kind"] == "snapshot" && self.held.as_ref() == Some(&snapshot_hash(&json)) {
                json = r#"{"kind":"synchronized"}"#.to_owned();
            }
            let line = Bytes::from(format!("data: {json}\n\n"));
            self.sender.send(line).await.map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}
