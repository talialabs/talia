//! `POST /api/preview/open` (`preview/http.ts`, `preview/ThreadBrowser.ts`):
//! `browser open`, run in a thread's terminal, opens an address in a new, shown
//! tab of that thread's browser.
//!
//! This gives access, so who may and what may be opened are all here: a session
//! with `preview:operate`, and a web address, never a scheme that starts an app.
//! Authentication, then the body, then the scope, as upstream refuses them.

use std::convert::Infallible;

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_contracts::{ThreadId, TrimmedNonEmptyString};
use url::Url;

use crate::feature::Services;
use crate::model::Runtime;
use crate::sessions::Open;

pub(crate) const PATH: &str = "/api/preview/open";
const SCOPE: &str = "preview:operate";
/// What a client of an older server knows it by (`authScopeRequiredResponse`).
const OLDER_SCOPE: &str = "orchestration:operate";
/// Counted in UTF-16 code units, as `isMaxLength` counts.
const URL_MOST: usize = 2048;
const BODY_MOST: usize = 1024 * 1024;
const JSON: &str = "application/json";

/// `EnvironmentPreviewOpenRequest`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenRequest {
    thread_id: ThreadId,
    url: TrimmedNonEmptyString,
}

fn answer(status: StatusCode, body: &Value) -> Response {
    let body = talia_json::stringify(body);
    (status, [(header::CONTENT_TYPE, JSON)], body).into_response()
}

/// Upstream's `EnvironmentScopeRequiredError` for operating the preview.
pub(crate) fn may_not_operate(trace_id: &str) -> Response {
    answer(
        StatusCode::FORBIDDEN,
        &json!({
            "_tag": "EnvironmentScopeRequiredError",
            "code": "insufficient_scope",
            "requiredScope": OLDER_SCOPE,
            "requiredPermission": SCOPE,
            "traceId": trace_id,
        }),
    )
}

/// No body and, as upstream's, no length.
fn empty(status: StatusCode) -> Response {
    let nothing = futures_util::stream::empty::<Result<Bytes, Infallible>>();
    (status, Body::from_stream(nothing)).into_response()
}

fn too_large() -> Response {
    let mut response = empty(StatusCode::PAYLOAD_TOO_LARGE);
    let close = header::HeaderValue::from_static("close");
    response.headers_mut().insert(header::CONNECTION, close);
    response
}

/// `EnvironmentPreviewOpenUrl`: what `new URL` reads as `http:` or `https:`.
fn web_address(url: &str) -> bool {
    url.encode_utf16().count() <= URL_MOST
        && Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

async fn read(parts: &Parts, body: Body) -> Result<OpenRequest, Response> {
    let content_type = parts.headers.get(header::CONTENT_TYPE).map_or_else(
        || JSON.to_owned(),
        |value| {
            let value = String::from_utf8_lossy(value.as_bytes());
            let essence = value.split(';').next().unwrap_or_default();
            essence.trim().to_ascii_lowercase()
        },
    );
    if content_type != JSON {
        let refusal = format!("Unsupported content-type: {content_type}");
        let headers = [(header::CONTENT_TYPE, "text/plain")];
        return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, headers, refusal).into_response());
    }
    let length = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|length| length.to_str().ok()?.parse::<usize>().ok());
    if length.is_some_and(|length| length > BODY_MOST) {
        return Err(too_large());
    }
    let bytes = to_bytes(body, BODY_MOST).await.map_err(|_| too_large())?;
    // Into an object first: serde would take an array for a struct too.
    talia_json::from_str::<Map<String, Value>>(&String::from_utf8_lossy(&bytes))
        .ok()
        .and_then(|object| OpenRequest::deserialize(Value::Object(object)).ok())
        .filter(|asked| web_address(asked.url.as_ref()))
        .ok_or_else(|| empty(StatusCode::BAD_REQUEST))
}

pub(crate) async fn serve(services: &Services, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let session = match services.auth.authenticate(&parts).await {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let asked = match read(&parts, body).await {
        Ok(asked) => asked,
        Err(refusal) => return refusal,
    };
    let trace_id = services.uuids.v4().replace('-', "");
    if !session.has_scope(SCOPE) {
        return may_not_operate(&trace_id);
    }
    // A tab with no automation owner: every client can show it, and no agent
    // holds it. Upstream's desktop app may be set to open links outside; talia
    // has no desktop mode, so the page opens in the app.
    let opened = services.sessions.open(Open {
        thread_id: asked.thread_id.to_string(),
        url: Some(asked.url.to_string()),
        runtime: Some(Runtime::Server),
        reveal: Some(true),
        ..Open::default()
    });
    match opened {
        Ok(_) => answer(StatusCode::OK, &json!({ "target": "app" })),
        Err(error) => {
            tracing::error!(%error, %trace_id, "a page was not opened in a thread's browser");
            answer(
                StatusCode::INTERNAL_SERVER_ERROR,
                &json!({
                    "_tag": "EnvironmentInternalError",
                    "code": "internal_error",
                    "reason": "preview_open_failed",
                    "traceId": trace_id,
                }),
            )
        }
    }
}
