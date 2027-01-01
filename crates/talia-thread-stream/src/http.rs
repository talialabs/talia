//! The thread routes of upstream's `v2/http.ts`: the whole thread, its bounded
//! window with an `ETag`, the history before the window and the transcript.
//!
//! Refusals come in upstream's order: sign-in, then the protocol header and
//! the query (400 with no body), then the scope. CORS and compression are the
//! server's (`talia_web::around_routes`), as for every route.
//!
//! With `detach=1` upstream folds finished work whether or not the client sent
//! `deferWork=1`; here only a client that asks gets folds.

use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt::Write as _;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::Path;
use axum::http::request::Parts;
use axum::http::{HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::{Need, Registry, Want};
use talia_auth::SessionCheck;
use talia_contracts::strings::js_trim;
use talia_kernel::{Env, LogRuns};
use talia_model::{ThreadId, TurnItem};
use talia_store::Store;
use talia_store::rusqlite::Connection;
use talia_timeline::history::{HistoryCache, HistoryRequest, history_page_cached};
use talia_timeline::paging::Cursor;
use talia_timeline::{
    Fold, SnapshotOptions, WireOptions, Work, bounded_snapshot, full_snapshot, policy, snapshot,
    snapshot_window, transcript,
};
use tokio::sync::Semaphore;

use crate::StreamError;
use crate::command_output::CommandOutputHub;

const PROTOCOL_HEADER: &str = "x-t3-orchestration-protocol";
const PROTOCOL_VERSION: &str = "2";
const READ_SCOPE: &str = "orchestration:read";
const CACHE_CONTROL: &str = "private, no-cache";

const BOUNDED_QUERY: &[&str] = &[
    "deferWork",
    "deferTurns",
    "compactTurnItems",
    "dedupeBodies",
    "compactIds",
    "compactItemBodies",
    "pruneOffWindowMessages",
    "historyGap",
];
const HISTORY_QUERY: &[&str] = &[
    "cursor",
    "throughEntryId",
    "throughStart",
    "view",
    "deferWork",
    "deferTurns",
    "detach",
    "dedupeBodies",
    "compactIds",
    "compactItemBodies",
];

#[derive(Clone)]
struct Services {
    store: Need<Store>,
    env: Need<Env>,
    auth: Need<dyn SessionCheck>,
    runs: Want<LogRuns>,
    /// What running commands have printed.
    output: Arc<CommandOutputHub>,
    /// Two exports at a time: more could hold every SQLite reader and stall
    /// the opening of threads.
    exports: Arc<Semaphore>,
    /// The whole indexes of the threads whose history needed one.
    history: Arc<HistoryCache>,
}

pub(crate) fn register(app: &mut Registry, output: Arc<CommandOutputHub>) {
    let services = Services {
        output,
        exports: Arc::new(Semaphore::new(2)),
        history: Arc::default(),
        store: app.needs::<Store>(),
        env: app.needs::<Env>(),
        auth: app.needs::<dyn SessionCheck>(),
        runs: app.wants(),
    };
    let base = "/api/orchestration/threads/{thread_id}";
    let with = services.clone();
    let full = get(move |Path(id): Path<String>, parts: Parts| full(with.clone(), id, parts));
    let with = services.clone();
    let bounded = get(move |Path(id): Path<String>, parts: Parts| bounded(with.clone(), id, parts));
    let with = services.clone();
    let history = get(move |Path(id): Path<String>, parts: Parts| history(with.clone(), id, parts));
    let export =
        get(move |Path(id): Path<String>, parts: Parts| export(services.clone(), id, parts));
    for (path, route) in [
        (base.to_owned(), full),
        (format!("{base}/bounded"), bounded),
        (format!("{base}/history"), history),
        (format!("{base}/transcript"), export),
    ] {
        app.http(Method::GET, &path, route);
    }
}

/// The query's `known` keys, or `None` where one is given twice, which is no
/// string to upstream's schema. Other keys are not looked at.
fn query(uri: &Uri, known: &[&'static str]) -> Option<HashMap<&'static str, String>> {
    let mut found = HashMap::new();
    let pairs = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes());
    for (key, value) in pairs {
        if let Some(key) = known.iter().find(|known| **known == key)
            && found.insert(*key, value.into_owned()).is_some()
        {
            return None;
        }
    }
    Some(found)
}

/// What `history`'s schema makes of its query: the query, its text trimmed.
fn history_query(uri: &Uri) -> Option<HashMap<&'static str, String>> {
    let query = query(uri, HISTORY_QUERY)?;
    let filled = |text: &String| !js_trim(text).is_empty();
    let start = query.get("throughStart").is_none_or(|value| value == "1");
    let view = query
        .get("view")
        .is_none_or(|view| matches!(view.as_str(), "conversation" | "activity" | "work"));
    let through = query.get("throughEntryId").is_none_or(filled);
    query.get("cursor").filter(|cursor| filled(cursor))?;
    if !(start && view && through) {
        return None;
    }
    let mut query = query;
    for key in ["cursor", "throughEntryId"] {
        if let Some(value) = query.get_mut(key) {
            *value = js_trim(value).to_owned();
        }
    }
    Some(query)
}

/// The id that goes into an error, so that it can be found in the log.
struct Trace(String);

impl Trace {
    fn refuse(&self, status: StatusCode, mut body: Value) -> Response {
        body["traceId"] = self.0.clone().into();
        let body = talia_json::stringify(&body);
        (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
    }

    /// A read that failed: `reason` names the route's own failure.
    fn failed(&self, error: &StreamError, reason: &str) -> Response {
        if let StreamError::Timeline(talia_timeline::Error::NotFound(_)) = error {
            return self.refuse(
                StatusCode::NOT_FOUND,
                json!({
                    "_tag": "EnvironmentResourceNotFoundError",
                    "code": "not_found",
                    "reason": "thread_not_found",
                }),
            );
        }
        tracing::error!(%error, trace_id = %self.0, reason, "a thread route failed");
        self.internal(reason)
    }

    fn internal(&self, reason: &str) -> Response {
        self.refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "_tag": "EnvironmentInternalError",
                "code": "internal_error",
                "reason": reason,
            }),
        )
    }
}

impl Services {
    /// Lets a request through, or says why not. `input` is what the route's
    /// schema makes of the request, `None` if it refuses it.
    async fn admit<T>(&self, parts: &Parts, input: Option<T>) -> Result<(T, Trace), Response> {
        let session = self.auth.get().authenticate(parts).await?;
        let protocol = parts
            .headers
            .get(PROTOCOL_HEADER)
            .is_some_and(|version| version == PROTOCOL_VERSION);
        let Some(input) = input.filter(|_| protocol) else {
            return Err(empty(StatusCode::BAD_REQUEST));
        };
        let trace = Trace(self.env.get().uuids.v4().replace('-', ""));
        if !session.has_scope(READ_SCOPE) {
            return Err(trace.refuse(
                StatusCode::FORBIDDEN,
                json!({
                    "_tag": "EnvironmentScopeRequiredError",
                    "code": "insufficient_scope",
                    "requiredScope": READ_SCOPE,
                    "requiredPermission": READ_SCOPE,
                }),
            ));
        }
        Ok((input, trace))
    }

    /// The response body `load` reads for the thread, as text.
    async fn body(
        &self,
        id: ThreadId,
        load: impl FnOnce(&Connection, &ThreadId) -> Result<Value, StreamError> + Send + 'static,
    ) -> Result<String, StreamError> {
        self.store
            .get()
            .read(move |conn| Ok(talia_json::stringify(&load(conn, &id)?)))
            .await
    }
}

/// No body and, as upstream's, no length.
fn empty(status: StatusCode) -> Response {
    let nothing = futures_util::stream::empty::<Result<Bytes, Infallible>>();
    (status, Body::from_stream(nothing)).into_response()
}

fn json_body(body: impl Into<Body>) -> Response {
    let headers = [(header::CONTENT_TYPE, "application/json")];
    (headers, body.into()).into_response()
}

async fn full(services: Services, id: String, parts: Parts) -> Response {
    let (id, trace) = match services.admit(&parts, ThreadId::new(id).ok()).await {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    let load = |conn: &Connection, id: &ThreadId| {
        let response = full_snapshot(snapshot(conn, id)?, WireOptions::default())?;
        Ok(Value::Object(response.fields))
    };
    match services.body(id, load).await {
        // Upstream streams this one, without a length.
        Ok(body) => json_body(Body::from_stream(futures_util::stream::iter([Ok::<
            _,
            Infallible,
        >(
            Bytes::from(body),
        )]))),
        Err(error) => trace.failed(&error, "orchestration_thread_snapshot_failed"),
    }
}

/// The whole thread for attaching it elsewhere, with what running commands
/// have printed.
async fn export(services: Services, id: String, parts: Parts) -> Response {
    let (id, trace) = match services.admit(&parts, ThreadId::new(id).ok()).await {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    // The semaphore is never closed, so this waits and does not fail.
    let _permit = services.exports.acquire().await;
    let output = Arc::clone(&services.output);
    let read = move |conn: &Connection| {
        let Some(mut found) = transcript::transcript(conn, &id)? else {
            return Ok(None);
        };
        for row in &mut found.items {
            if matches!(&*row.item, TurnItem::CommandExecution(_)) {
                row.item = Arc::new(output.live_output((*row.item).clone()));
            }
        }
        if found.too_large() {
            return Ok(None);
        }
        let body = talia_json::stringify(&serde_json::to_value(&found)?);
        Ok::<_, StreamError>(Some(body))
    };
    match services.store.get().read(read).await {
        Ok(Some(body)) => json_body(body),
        Ok(None) => trace.refuse(
            StatusCode::BAD_REQUEST,
            json!({
                "_tag": "EnvironmentRequestInvalidError",
                "code": "invalid_request",
                "reason": "thread_transcript_too_large",
            }),
        ),
        Err(error) => trace.failed(&error, "orchestration_thread_snapshot_failed"),
    }
}

/// `matchesIfNoneMatch`: `*`, or a member of the list that is `etag` up to
/// weakness.
fn matches_if_none_match(header: &str, etag: &str) -> bool {
    if js_trim(header) == "*" {
        return true;
    }
    let target = etag.strip_prefix("W/").unwrap_or(etag);
    let blank = [' ', '\t'];
    // A member starts the header or follows a comma.
    let starts = std::iter::once(0).chain(header.match_indices(',').map(|(at, _)| at + 1));
    let mut taken = 0;
    for start in starts {
        // A comma inside the last quoted tag starts nothing.
        if start > 0 && start - 1 < taken {
            continue;
        }
        let rest = header[start..].trim_start_matches(blank);
        let rest = rest
            .strip_prefix("W/")
            .or_else(|| rest.strip_prefix("w/"))
            .unwrap_or(rest);
        let Some(close) = rest.strip_prefix('"').and_then(|inner| inner.find('"')) else {
            continue;
        };
        let (tag, after) = rest.split_at(close + 2);
        let after = after.trim_start_matches(blank);
        if !(after.is_empty() || after.starts_with(',')) {
            continue;
        }
        if tag == target {
            return true;
        }
        taken = header.len() - after.len();
    }
    false
}

fn etag(body: &str) -> String {
    let mut etag = String::from("W/\"tbs-");
    for byte in &Sha256::digest(body.as_bytes())[..16] {
        // Writing to a `String` does not fail.
        let _ = write!(etag, "{byte:02x}");
    }
    etag.push('"');
    etag
}

async fn bounded(services: Services, id: String, parts: Parts) -> Response {
    let input = ThreadId::new(id).ok().zip(query(&parts.uri, BOUNDED_QUERY));
    let ((id, query), trace) = match services.admit(&parts, input).await {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    let flag = |name: &str| query.get(name).is_some_and(|value| value == "1");
    let prune = flag("pruneOffWindowMessages");
    let options = SnapshotOptions {
        row_limit: policy::SNAPSHOT_ROW_LIMIT,
        user_turn_limit: Some(policy::PAGE.max_user_turns),
        prune_off_window_messages: prune,
        detach_prompt: flag("historyGap"),
        fold: Fold::asked(flag("deferWork"), flag("deferTurns")),
    };
    let wire = WireOptions {
        compact_turn_items: flag("compactTurnItems"),
        dedupe_bodies: flag("dedupeBodies"),
        compact_ids: flag("compactIds"),
        compact_item_bodies: flag("compactItemBodies"),
        prune_off_window_messages: prune,
    };
    let load = move |conn: &Connection, id: &ThreadId| {
        let response = bounded_snapshot(snapshot_window(conn, id, &options)?, wire)?;
        Ok(Value::Object(response.fields))
    };
    let body = match services.body(id, load).await {
        Ok(body) => body,
        Err(error) => return trace.failed(&error, "orchestration_thread_history_failed"),
    };
    let etag = etag(&body);
    let held: Vec<&str> = parts
        .headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    let unchanged = !held.is_empty() && matches_if_none_match(&held.join(", "), &etag);
    let mut response = if unchanged {
        let mut response = empty(StatusCode::NOT_MODIFIED);
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        response
    } else {
        // Not in the tag, so that a server that started again still says that nothing changed.
        let run = services.runs.get().and_then(|runs| runs.name());
        json_body(match (run, body.strip_prefix('{')) {
            (Some(run), Some(fields)) => format!("{{\"eventLogId\":\"{run}\",{fields}"),
            _ => body,
        })
    };
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL),
    );
    if let Ok(etag) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, etag);
    }
    response
}

async fn history(services: Services, id: String, parts: Parts) -> Response {
    let input = ThreadId::new(id).ok().zip(history_query(&parts.uri));
    let ((id, mut query), trace) = match services.admit(&parts, input).await {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    let Ok(cursor) = Cursor::decode(&query.remove("cursor").unwrap_or_default()) else {
        return trace.refuse(
            StatusCode::BAD_REQUEST,
            json!({
                "_tag": "EnvironmentRequestInvalidError",
                "code": "invalid_request",
                "reason": "invalid_history_cursor",
            }),
        );
    };
    let flag = |name: &str| query.get(name).is_some_and(|value| value == "1");
    let view = |name: &str| query.get("view").is_some_and(|view| view == name);
    let conversation = view("conversation");
    let request = HistoryRequest {
        cursor,
        through_start: flag("throughStart"),
        conversation_only: conversation,
        through_entry_id: query.get("throughEntryId").cloned(),
        detach: flag("detach"),
        work: Work::asked(
            view("work"),
            conversation,
            flag("deferWork"),
            flag("deferTurns"),
        ),
    };
    let wire = WireOptions {
        dedupe_bodies: flag("dedupeBodies"),
        compact_ids: flag("compactIds"),
        compact_item_bodies: flag("compactItemBodies"),
        ..WireOptions::default()
    };
    let cache = Arc::clone(&services.history);
    let load = move |conn: &Connection, id: &ThreadId| {
        let page = history_page_cached(conn, &cache, id, &request, wire)?;
        Ok(Value::Object(page))
    };
    match services.body(id, load).await {
        Ok(body) => json_body(body),
        Err(error) => trace.failed(&error, "orchestration_thread_history_failed"),
    }
}
