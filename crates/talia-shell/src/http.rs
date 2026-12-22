//! `GET /api/orchestration/shell` (`v2/http.ts`): authentication, then the
//! protocol header, then the scope, as upstream refuses them.
//!
//! `resumeFrom` is not looked at: upstream's answer is then a snapshot, which
//! a client that sent it takes as well.

use std::collections::HashMap;
use std::convert::Infallible;

use axum::body::{Body, Bytes};
use axum::extract::Query;
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get};
use serde_json::{Value, json};

use crate::feature::Services;
use crate::{Form, Trims};

const PROTOCOL_HEADER: &str = "x-t3-orchestration-protocol";
const PROTOCOL_VERSION: &str = "2";
const READ_SCOPE: &str = "orchestration:read";

fn answer_json(status: StatusCode, body: &Value) -> Response {
    let body = talia_json::stringify(body);
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// No body and, as upstream's, no length.
fn empty(status: StatusCode) -> Response {
    let nothing = futures_util::stream::empty::<Result<Bytes, Infallible>>();
    (status, Body::from_stream(nothing)).into_response()
}

async fn shell(services: Services, parts: Parts) -> Response {
    let session = match services.auth.get().authenticate(&parts).await {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let protocol = parts.headers.get(PROTOCOL_HEADER);
    let query = Query::<HashMap<String, String>>::try_from_uri(&parts.uri);
    let (Some(PROTOCOL_VERSION), Ok(Query(query))) =
        (protocol.and_then(|value| value.to_str().ok()), query)
    else {
        return empty(StatusCode::BAD_REQUEST);
    };
    let trace_id = services.env.get().uuids.v4().replace('-', "");
    if !session.has_scope(READ_SCOPE) {
        return answer_json(
            StatusCode::FORBIDDEN,
            &json!({
                "_tag": "EnvironmentScopeRequiredError",
                "code": "insufficient_scope",
                "requiredScope": READ_SCOPE,
                "requiredPermission": READ_SCOPE,
                "traceId": trace_id,
            }),
        );
    }
    let flag = |name: &str| query.get(name).is_some_and(|value| value == "1");
    let trims = Trims {
        idle_subagents: flag("omitIdleSubagents"),
        older_settled: flag("omitOlderSettled"),
    };
    let form = Form {
        compact_shell: flag("compactShell"),
        compact_ids: flag("compactIds"),
    };
    match services.reader().http_snapshot(trims, form).await {
        Ok(body) => answer_json(StatusCode::OK, &body),
        Err(error) => {
            tracing::error!(%error, %trace_id, "the shell snapshot failed");
            answer_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                &json!({
                    "_tag": "EnvironmentInternalError",
                    "code": "internal_error",
                    "reason": "orchestration_snapshot_failed",
                    "traceId": trace_id,
                }),
            )
        }
    }
}

pub(crate) fn route(services: Services) -> MethodRouter {
    get(move |parts: Parts| shell(services.clone(), parts))
}
