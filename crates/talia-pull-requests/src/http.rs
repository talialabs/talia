//! `POST /api/pull-requests/diff` (`pullRequest/http.ts`): authentication,
//! then the body, then the scope, as upstream refuses them. A patch is large,
//! so it goes over HTTP rather than the socket.

use axum::body::Bytes;
use axum::extract::{FromRequest as _, Request};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, post};
use serde_json::{Value, json};
use talia_app::Need;
use talia_auth::SessionCheck;
use talia_contracts_rpc::PullRequestRef;
use talia_kernel::Env;

const READ: &str = "orchestration:read";

fn answer(status: StatusCode, body: &Value) -> Response {
    match talia_json::to_string(body) {
        Ok(body) => {
            let headers = [(header::CONTENT_TYPE, "application/json")];
            (status, headers, body).into_response()
        }
        Err(error) => {
            tracing::error!(%error, "an answer could not be written");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// The body as `PullRequestDiffInput`: a reference, and which part to read.
fn diff_input(body: &[u8]) -> Option<Value> {
    let mut input = serde_json::from_slice::<Value>(body).ok()?;
    serde_json::from_value::<PullRequestRef>(input.clone()).ok()?;
    let fields = input.as_object_mut()?;
    for key in ["cursor", "commit", "path"] {
        let Some(value) = fields.get(key) else {
            continue;
        };
        let text = value.as_str()?;
        // A path is a file's name as it is; the others are trimmed.
        let text = match key {
            "path" => text,
            _ => talia_prims::js::trim(text),
        };
        if text.is_empty() {
            return None;
        }
        let text = text.to_owned();
        fields.insert(key.to_owned(), Value::from(text));
    }
    Some(input)
}

/// The route over `read`, which answers the diff or the error of the contract.
pub(crate) fn diff_route<Read, Answered>(
    auth: Need<dyn SessionCheck>,
    env: Need<Env>,
    read: Read,
) -> MethodRouter
where
    Read: Fn(Value) -> Answered + Clone + Send + Sync + 'static,
    Answered: Future<Output = Result<Value, Value>> + Send + 'static,
{
    post(move |request: Request| {
        let (auth, env, read) = (auth.clone(), env.clone(), read.clone());
        async move {
            let (parts, body) = request.into_parts();
            let session = match auth.get().authenticate(&parts).await {
                Ok(session) => session,
                Err(refused) => return refused,
            };
            // Only now, and up to axum's 2 MB: a stranger sends nothing here.
            let body = Bytes::from_request(Request::from_parts(parts, body), &()).await;
            let body = match body {
                Ok(body) => body,
                Err(refused) => return refused.into_response(),
            };
            let Some(input) = diff_input(&body) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            if !session.has_scope(READ) {
                let refused = json!({
                    "_tag": "EnvironmentScopeRequiredError",
                    "code": "insufficient_scope",
                    "requiredScope": READ,
                    "requiredPermission": READ,
                    "traceId": env.get().uuids.v4().replace('-', ""),
                });
                return answer(StatusCode::FORBIDDEN, &refused);
            }
            match read(input).await {
                Ok(found) => answer(StatusCode::OK, &found),
                Err(error) => answer(StatusCode::SERVICE_UNAVAILABLE, &error),
            }
        }
    })
}
