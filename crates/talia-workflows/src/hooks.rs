//! The web address a webhook trigger listens at. SECURITY: whoever holds a
//! hook's URL can start runs of its workflow, with any request the workflow
//! takes, without signing in. The token in the URL is all there is to it, as
//! upstream has it. Upstream: `scheduledTasks/webhookRoute.ts` and `deliver` in
//! `workflows/WorkflowEngine.ts`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::{Body, BodyDataStream};
use axum::extract::{Path, Request};
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use axum::routing::{MethodRouter, any};
use futures_util::StreamExt as _;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use talia_app::{BodyDeadline, Want};
use talia_kernel::{HookAnswer, HookRequest, RelayHooks, RelayedDelivery, TaskHooks};
use talia_prims::{Clock, meter};
use talia_store::rusqlite::params;
use talia_store::{FromRow, Query as _};

use crate::definitions::{Definition, Registered};
use crate::engine::{Engine, RunError};
use crate::service::Service;

/// Every hook of a workflow starts with it; other hooks are scheduled tasks'.
const PREFIX: &str = "wf-";
pub(crate) const ROUTE: &str = "/api/hooks/{hook_id}/{token}";
/// Upstream's router takes a slash at the end of any address for none.
pub(crate) const ROUTE_WITH_SLASH: &str = "/api/hooks/{hook_id}/{token}/";
pub(crate) const MAX_BODY_BYTES: usize = 1024 * 1024;
/// How much of a body is read away once its request is refused, for how long in
/// all, and for how long while nothing arrives: anybody can send one.
const READ_AWAY_BYTES: usize = 32 * 1024 * 1024;
const READ_AWAY: Duration = Duration::from_secs(15);
const READ_AWAY_QUIET: Duration = Duration::from_secs(2);
const OUTCOME: HeaderName = HeaderName::from_static("x-t3-hook-outcome");
/// The relay's limit for one hook, kept here too: a hook's URL can be called
/// without the relay.
const RUNS_PER_MINUTE: usize = 60;
/// Delivery ids that common senders put on a request and keep when they send it
/// again.
const DELIVERY_HEADERS: [&str; 6] = [
    "x-github-delivery",
    "x-gitea-delivery",
    "x-gitlab-event-uuid",
    "linear-delivery",
    "webhook-id",
    "idempotency-key",
];

/// When each hook started runs in the last minute.
#[derive(Default)]
pub(crate) struct Rates(Mutex<HashMap<String, Vec<i64>>>);

impl Rates {
    /// Takes one of this minute's starts, when there is one left.
    fn take(&self, hook: &str, now: i64) -> bool {
        let mut starts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let recent = starts.entry(hook.to_owned()).or_default();
        recent.retain(|at| now - at < 60_000);
        if recent.len() >= RUNS_PER_MINUTE {
            return false;
        }
        recent.push(now);
        true
    }
}

/// `encodeURIComponent`, with the dot encoded too: the dot between a hook id's
/// two parts is then in neither.
fn part(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

pub(crate) struct Hook {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) definition: Definition,
}

/// The hooks of the newest version of each workflow.
pub(crate) fn hooks(registered: &Registered) -> Vec<Hook> {
    let mut names: Vec<&str> = Vec::new();
    for definition in registered.definitions.iter() {
        if !names.contains(&definition.name.as_str()) {
            names.push(&definition.name);
        }
    }
    let mut hooks = Vec::new();
    for definition in names.into_iter().filter_map(|name| registered.latest(name)) {
        for trigger in &definition.triggers {
            if let ("webhook", Some(name)) = (trigger.kind.as_str(), &trigger.name) {
                hooks.push(Hook {
                    id: format!("{PREFIX}{}.{}", part(&definition.name), part(name)),
                    name: name.clone(),
                    definition: definition.clone(),
                });
            }
        }
    }
    hooks
}

struct Token(String);

impl FromRow for Token {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self(row.get(0)?))
    }
}

/// Gives each new hook its secret. A hook keeps it for as long as the database.
pub(crate) async fn keep(engine: &Engine) -> talia_store::Result<()> {
    let fresh: Vec<(String, String)> = hooks(&engine.registered())
        .into_iter()
        .map(|hook| (hook.id, engine.env.uuids.v4()))
        .collect();
    if fresh.is_empty() {
        return Ok(());
    }
    engine
        .store
        .write(move |tx| -> talia_store::Result<()> {
            for (id, token) in &fresh {
                tx.run(
                    "INSERT INTO workflow_hooks (hook_id, token) VALUES (?1, ?2) \
                     ON CONFLICT (hook_id) DO NOTHING",
                    params![id, token],
                )?;
            }
            Ok(())
        })
        .await
}

/// Compares hashes, so the comparison does not tell either string's length.
fn matches(given: &str, held: &str) -> bool {
    Sha256::digest(given.as_bytes())
        .as_slice()
        .ct_eq(Sha256::digest(held.as_bytes()).as_slice())
        .into()
}

pub(crate) enum Refused {
    /// The request does not fit the workflow.
    Input(String),
    Busy,
    Failed(RunError),
}

impl<E: Into<RunError>> From<E> for Refused {
    fn from(error: E) -> Self {
        match error.into() {
            RunError::Input(problem) => Self::Input(problem),
            error => Self::Failed(error),
        }
    }
}

/// The hook this token opens; none for a hook or a token that is not there,
/// which read the same, so the URL does not say which hooks exist.
pub(crate) async fn opened(
    engine: &Arc<Engine>,
    hook_id: &str,
    token: &str,
) -> Result<Option<Hook>, Refused> {
    let Some(hook) = hooks(&engine.registered())
        .into_iter()
        .find(|hook| hook.id == hook_id)
    else {
        return Ok(None);
    };
    let id = hook.id.clone();
    let held = engine
        .store
        .read(move |conn| -> talia_store::Result<Option<Token>> {
            conn.first("SELECT token FROM workflow_hooks WHERE hook_id = ?1", [id])
        })
        .await?;
    Ok(held
        .is_some_and(|held| matches(token, &held.0))
        .then_some(hook))
}

/// Starts the run `request` asks for; none when nothing is [`opened`].
pub(crate) async fn deliver(
    engine: &Arc<Engine>,
    hook_id: &str,
    token: &str,
    request: Value,
    relayed: Option<RelayedDelivery>,
) -> Result<Option<String>, Refused> {
    let Some(hook) = opened(engine, hook_id, token).await? else {
        return Ok(None);
    };
    let read = engine
        .ask(
            &hook.definition,
            "hook_key",
            json!({ "trigger": hook.name, "request": request }),
            Some(crate::engine::ASK_LIMIT),
        )
        .await?;
    if let Some(problem) = read["problem"].as_str() {
        return Err(Refused::Input(problem.to_owned()));
    }
    // A sender's own delivery id is kept on its retry, so the retry is the same
    // run; so is the account service's for what it sends again.
    let sent = || {
        DELIVERY_HEADERS.iter().find_map(|name| {
            let value = request["headers"][*name].as_str()?;
            (!value.is_empty()).then(|| format!("{name}:{value}"))
        })
    };
    let key = read["key"]
        .as_str()
        .map(str::to_owned)
        .or_else(sent)
        .or_else(|| relayed.map(|relayed| format!("relay:{}", relayed.id)))
        .unwrap_or_else(|| engine.env.uuids.v4());
    let key = format!("hook:{}:{key}", hook.id);
    let workflow = hook.definition.name.clone();
    // A retry of a run that exists starts nothing, so it takes none of the
    // minute.
    if !engine.seen(&workflow, &key).await?
        && !engine.rates.take(&hook.id, engine.env.clock.now_millis())
    {
        return Err(Refused::Busy);
    }
    Ok(Some(engine.start(&workflow, request, &key).await?))
}

fn answer(status: StatusCode, body: &Value, outcome: &'static str) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (OUTCOME, outcome),
    ];
    (status, headers, talia_json::stringify(body)).into_response()
}

fn error(status: StatusCode, code: &'static str, outcome: &'static str) -> Response {
    answer(status, &json!({ "error": code }), outcome)
}

/// The headers as a workflow reads them. Senders do not use cookies, so the
/// request carries none.
fn read_headers(headers: &HeaderMap) -> Map<String, Value> {
    let mut read = Map::new();
    for name in headers.keys() {
        if name == header::COOKIE || name == header::SET_COOKIE {
            continue;
        }
        let values: Vec<String> = headers
            .get_all(name)
            .iter()
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
            .collect();
        read.insert(name.as_str().to_owned(), values.join(", ").into());
    }
    read
}

/// The headers as upstream's server hands them on: each name once, the values
/// of a repeated one joined, except where only the first counts. Bytes are read
/// as Latin-1. No cookies, which senders do not use.
fn received_headers(headers: &HeaderMap) -> Vec<(String, String)> {
    const FIRST_ONLY: [&str; 17] = [
        "age",
        "authorization",
        "content-length",
        "content-type",
        "etag",
        "expires",
        "from",
        "host",
        "if-modified-since",
        "if-unmodified-since",
        "last-modified",
        "location",
        "max-forwards",
        "proxy-authorization",
        "referer",
        "retry-after",
        "server",
    ];
    headers
        .keys()
        .filter(|name| *name != header::COOKIE && *name != header::SET_COOKIE)
        .map(|name| {
            let mut values = headers
                .get_all(name)
                .iter()
                .map(|value| value.as_bytes().iter().map(|&b| char::from(b)).collect());
            let name = name.as_str();
            let value = if FIRST_ONLY.contains(&name) || name == "user-agent" {
                values.next().unwrap_or_default()
            } else {
                values.collect::<Vec<String>>().join(", ")
            };
            (name.to_owned(), value)
        })
        .collect()
}

fn told(answered: &HookAnswer) -> Response {
    let status = StatusCode::from_u16(answered.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    answer(status, &answered.body, answered.outcome)
}

/// Reads what is left of a refused request's body, while the answer is on its
/// way. A sender that is still writing when the connection is closed gets an
/// error of its connection instead of the answer. Upstream reads all of it
/// (Node does, for the request timeout's 300 s); here it has an end.
fn read_away(mut body: BodyDataStream, clock: &Arc<dyn Clock>) {
    let late = clock.sleep(READ_AWAY);
    let clock = Arc::clone(clock);
    tokio::spawn(async move {
        let reading = async {
            let mut read = 0;
            while read <= READ_AWAY_BYTES {
                let quiet = clock.sleep(READ_AWAY_QUIET);
                tokio::select! {
                    piece = body.next() => match piece {
                        Some(Ok(piece)) => read += piece.len(),
                        _ => break,
                    },
                    () = quiet => break,
                }
            }
        };
        tokio::select! {
            () = reading => {}
            () = late => {}
        }
    });
}

fn failed(hook_id: &str, cause: &RunError) -> Response {
    tracing::warn!(hook = hook_id, error = %cause, "a workflow hook delivery failed");
    error(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", "error")
}

/// The answer to a request whose token opens no hook.
async fn refused(
    service: &Service,
    tasks: Option<&Arc<dyn TaskHooks>>,
    hook_id: &str,
    token: &str,
) -> Option<Response> {
    let unknown = || error(StatusCode::NOT_FOUND, "hook_not_found", "not_found");
    if !hook_id.starts_with(PREFIX) {
        let Some(tasks) = tasks else {
            return Some(unknown());
        };
        return tasks.refused(hook_id, token).await.as_ref().map(told);
    }
    match service.opens(hook_id, token).await {
        Ok(true) => None,
        Err(Refused::Failed(cause)) => Some(failed(hook_id, &cause)),
        _ => Some(unknown()),
    }
}

async fn received(
    service: Arc<Service>,
    tasks: Want<dyn TaskHooks>,
    relay: Want<dyn RelayHooks>,
    hook_id: String,
    token: String,
    request: Request<Body>,
) -> Response {
    let (parts, body) = request.into_parts();
    // Upstream registers four methods and its router answers HEAD with GET's
    // handler, which refuses it. Every other method finds no route.
    if !matches!(
        parts.method,
        Method::GET | Method::POST | Method::PUT | Method::PATCH | Method::HEAD
    ) {
        // No body and, as upstream's, no length.
        let nothing =
            futures_util::stream::empty::<Result<axum::body::Bytes, std::convert::Infallible>>();
        return (StatusCode::NOT_FOUND, Body::from_stream(nothing)).into_response();
    }
    if parts.method == Method::HEAD {
        let mut refused = error(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "method_not_allowed",
        );
        refused.headers_mut().insert(
            header::ALLOW,
            header::HeaderValue::from_static("GET, POST, PUT, PATCH"),
        );
        return refused;
    }
    let too_large = StatusCode::PAYLOAD_TOO_LARGE;
    let announced = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok());
    let clock = &service.ports.env.get().clock;
    let mut body = body.into_data_stream();
    if announced.is_some_and(|length| length > MAX_BODY_BYTES) {
        read_away(body, clock);
        return error(too_large, "body_too_large", "body_too_large");
    }
    // Upstream reads the body first. Here a stranger is told before, what
    // upstream tells after, so that the body of nobody's hook is never held.
    if let Some(refused) = refused(&service, tasks.get(), &hook_id, &token).await {
        read_away(body, clock);
        return refused;
    }
    BodyDeadline::vouch_for(&parts.extensions);
    // A chunked request says no length, so the reader itself is capped. The
    // server ends one that trickles in.
    let Some(whole) = read_whole(&mut body).await else {
        read_away(body, clock);
        // Upstream counts this refusal and not the one above.
        let relayed = parts.headers.contains_key("x-t3-relay-delivery-id");
        let source = if relayed { "relay" } else { "direct" };
        let labels = [("outcome", "body_too_large"), ("source", source)];
        meter::count(&meter::WEBHOOK_DELIVERIES, &labels);
        return error(too_large, "body_too_large_or_unreadable", "body_too_large");
    };
    let headers = received_headers(&parts.headers);
    let relayed = match relay.get() {
        Some(relay) => relay.delivery(&hook_id, &headers).await,
        None => None,
    };
    if !hook_id.starts_with(PREFIX) {
        let Some(tasks) = tasks.get() else {
            return error(StatusCode::NOT_FOUND, "hook_not_found", "not_found");
        };
        let request = HookRequest {
            hook_id,
            token,
            method: parts.method.to_string(),
            query: parts.uri.query().unwrap_or_default().to_owned(),
            headers,
            body: whole,
            relayed,
        };
        return told(&tasks.deliver(request).await);
    }
    let request = json!({
        "method": parts.method.as_str(),
        "headers": read_headers(&parts.headers),
        "query": parts.uri.query().unwrap_or_default(),
        "body": String::from_utf8_lossy(&whole),
    });
    match service.deliver(&hook_id, &token, request, relayed).await {
        Ok(Some(run_id)) => answer(
            StatusCode::ACCEPTED,
            &json!({ "runId": run_id }),
            "accepted",
        ),
        Ok(None) => error(StatusCode::NOT_FOUND, "hook_not_found", "not_found"),
        Err(Refused::Input(problem)) => answer(
            StatusCode::BAD_REQUEST,
            &json!({ "error": "invalid_request", "problem": problem }),
            "invalid",
        ),
        Err(Refused::Busy) => {
            let mut busy = error(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "rate_limited",
            );
            busy.headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from_static("60"));
            busy
        }
        Err(Refused::Failed(cause)) => failed(&hook_id, &cause),
    }
}

/// The body, or `None` when it is longer than a hook takes or did not arrive.
async fn read_whole(body: &mut BodyDataStream) -> Option<Vec<u8>> {
    let mut whole = Vec::new();
    while let Some(piece) = body.next().await {
        let piece = piece.ok()?;
        if whole.len() + piece.len() > MAX_BODY_BYTES {
            return None;
        }
        whole.extend_from_slice(&piece);
    }
    Some(whole)
}

/// Every hook of the server: a workflow's here, any other a scheduled task's.
pub(crate) fn route(
    service: Arc<Service>,
    tasks: Want<dyn TaskHooks>,
    relay: Want<dyn RelayHooks>,
) -> MethodRouter {
    any(
        move |Path((hook_id, token)): Path<(String, String)>, request: Request| {
            received(service, tasks, relay, hook_id, token, request)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{Rates, matches, part};

    #[test]
    fn a_hooks_id_is_upstreams() {
        // `encodeURIComponent(part).replaceAll(".", "%2E")`.
        assert_eq!(part("a.b c/é!'()*~-_"), "a%2Eb%20c%2F%C3%A9!'()*~-_");
    }

    #[test]
    fn a_hook_starts_sixty_runs_a_minute() {
        let rates = Rates::default();
        assert!((0..60).all(|_| rates.take("wf-a.b", 1_000)));
        assert!(!rates.take("wf-a.b", 60_999));
        assert!(rates.take("wf-a.c", 60_999));
        assert!(rates.take("wf-a.b", 61_000));
    }

    #[test]
    fn only_its_token_opens_a_hook() {
        assert!(matches("secret", "secret"));
        assert!(!matches("secret ", "secret"));
        assert!(!matches("", "secret"));
    }
}
