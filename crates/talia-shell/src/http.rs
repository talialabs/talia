//! `GET /api/orchestration/shell` (`v2/http.ts`). The server authenticates the
//! request and puts the client's session into its extensions; without one the
//! route answers nobody.
//!
//! `resumeFrom` is not looked at: upstream's answer is then a snapshot, which
//! a client that sent it takes as well.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Extension;
use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get};
use serde_json::{Value, json};
use talia_app::ClientSession;

use crate::feature::Services;
use crate::{Form, Trims};

const PROTOCOL_HEADER: &str = "x-t3-orchestration-protocol";
const PROTOCOL_VERSION: &str = "2";
const READ_SCOPE: &str = "orchestration:read";

fn answer_json(status: StatusCode, body: &Value) -> Response {
    let body = talia_json::stringify(body);
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

async fn shell(
    services: Services,
    headers: HeaderMap,
    query: HashMap<String, String>,
    session: Option<Arc<ClientSession>>,
) -> Response {
    let Some(session) = session else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let protocol = headers.get(PROTOCOL_HEADER).and_then(|v| v.to_str().ok());
    if protocol != Some(PROTOCOL_VERSION) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let trace_id = services.env.get().uuids.v4();
    if !session.has_scope(READ_SCOPE) {
        return answer_json(
            StatusCode::FORBIDDEN,
            &json!({
                "_tag": "EnvironmentScopeRequiredError",
                "code": "insufficient_scope",
                "requiredScope": READ_SCOPE,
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
    get(
        move |headers: HeaderMap,
              Query(query): Query<HashMap<String, String>>,
              session: Option<Extension<Arc<ClientSession>>>| {
            let session = session.map(|Extension(session)| session);
            shell(services.clone(), headers, query, session)
        },
    )
}
