//! The two routes the account service calls, in upstream's words
//! (`apps/server/src/cloud/http.ts`). Those of the apps are in `client.rs`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::http::header::{CACHE_CONTROL, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, PRAGMA};
use axum::http::request::Parts;
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::Response;
use axum::routing::post;
use serde::Serialize;
use serde_json::{Map, Value};
use talia_app::Registry;

use crate::asked::{Asked, Question, Refused};
use crate::feature::Shared;

pub(crate) const JSON: &str = "application/json";
/// A note is a kilobyte. Anybody can send one, so not much more is read.
const MOST: usize = 64 * 1024;

pub(crate) fn respond(
    status: StatusCode,
    body: impl Into<Body>,
    kind: Option<&'static str>,
) -> Response {
    let mut response = Response::new(body.into());
    *response.status_mut() = status;
    if let Some(kind) = kind {
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    }
    response
}

pub(crate) fn json(status: StatusCode, body: &impl Serialize) -> Response {
    match talia_json::to_vec(body) {
        Ok(body) => respond(status, body, Some(JSON)),
        Err(error) => {
            tracing::error!(%error, "could not write an answer");
            respond(StatusCode::INTERNAL_SERVER_ERROR, Body::empty(), None)
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Told {
    #[serde(rename = "_tag")]
    pub tag: &'static str,
    pub message: String,
}

fn refusal(refused: &Refused) -> Response {
    let (status, tag) = match refused {
        Refused::Note(_) => (StatusCode::UNAUTHORIZED, "EnvironmentHttpUnauthorizedError"),
        Refused::Used(_) => (StatusCode::CONFLICT, "EnvironmentHttpConflictError"),
        Refused::NotLinked | Refused::Health(_) | Refused::Mint(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "EnvironmentHttpInternalServerError",
        ),
    };
    if let Refused::Health(cause) | Refused::Mint(cause) = refused {
        tracing::error!("{refused} {cause}");
    }
    json(
        status,
        &Told {
            tag,
            message: refused.to_string(),
        },
    )
}

/// The JSON object in a request.
pub(crate) async fn object(parts: &Parts, body: Body) -> Result<Map<String, Value>, Response> {
    let header = |name| parts.headers.get(name).and_then(|it| it.to_str().ok());
    let kind = header(CONTENT_TYPE).map_or_else(
        || JSON.to_owned(),
        |value| {
            let essence = value.split(';').next().unwrap_or_default();
            talia_prims::js::trim(essence).to_ascii_lowercase()
        },
    );
    if kind != JSON {
        let text = format!("Unsupported content-type: {kind}");
        let status = StatusCode::UNSUPPORTED_MEDIA_TYPE;
        return Err(respond(status, text, Some("text/plain")));
    }
    let too_large = || {
        let mut response = respond(StatusCode::PAYLOAD_TOO_LARGE, Body::empty(), None);
        let headers = response.headers_mut();
        headers.insert(CONNECTION, HeaderValue::from_static("close"));
        response
    };
    let length = header(CONTENT_LENGTH).and_then(|length| length.parse::<usize>().ok());
    if length.is_some_and(|length| length > MOST) {
        return Err(too_large());
    }
    let body = axum::body::to_bytes(body, MOST).await;
    let body = body.map_err(|_| too_large())?;
    // Into an object first: serde would take an array for a struct too.
    talia_json::from_str(&String::from_utf8_lossy(&body)).map_err(|_| malformed())
}

/// It is not a request of the kind that belongs here.
pub(crate) fn malformed() -> Response {
    respond(StatusCode::BAD_REQUEST, Body::empty(), None)
}

/// What the service asks. Anybody can ask: what is in the note decides.
async fn question(request: Request) -> Result<Question, Response> {
    let (parts, body) = request.into_parts();
    let object = object(&parts, body).await?;
    let question: Question =
        serde_json::from_value(Value::Object(object)).map_err(|_| malformed())?;
    if talia_prims::js::trim(&question.proof).is_empty() {
        return Err(malformed());
    }
    Ok(question)
}

/// An answer that nothing on its way may keep.
pub(crate) fn unkept(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

fn answer(result: Result<impl Serialize, Refused>) -> Response {
    match result {
        Err(refused) => refusal(&refused),
        Ok(found) => unkept(json(StatusCode::OK, &found)),
    }
}

async fn health(asked: Arc<Asked>, request: Request) -> Response {
    match question(request).await {
        Ok(question) => answer(asked.health(question.proof).await),
        Err(refusal) => refusal,
    }
}

async fn mint(asked: Arc<Asked>, request: Request) -> Response {
    match question(request).await {
        Ok(question) => answer(asked.mint(question.proof).await),
        Err(refusal) => refusal,
    }
}

pub(crate) fn register(app: &mut Registry, shared: &Shared) {
    let asked = shared.clone();
    let handler = post(move |request: Request| health(asked.asked(), request));
    app.http(Method::POST, "/api/t3-connect/health", handler);
    let asked = shared.clone();
    let handler = post(move |request: Request| mint(asked.asked(), request));
    app.http(Method::POST, "/api/t3-connect/mint-credential", handler);
}
