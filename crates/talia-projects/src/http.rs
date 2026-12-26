//! `GET /api/projects` and `POST /api/projects/mutate` (`project/http.ts`):
//! authentication, then the body, then the scope, as upstream refuses them.

use std::convert::Infallible;
use std::sync::Arc;

use axum::body::{Body, Bytes, to_bytes};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use serde::Deserialize as _;
use serde_json::{Map, Value, json};
use talia_app::{ClientSession, Need, Reason};
use talia_auth::SessionCheck;
use talia_contracts_rpc::{Project, ProjectMutation};
use talia_kernel::Env;
use talia_model::Timestamp;

use crate::clones::Clones;
use crate::error::ProjectError;
use crate::rpc;
use crate::service::Projects;

const READ: &str = "orchestration:read";
const OPERATE: &str = "orchestration:operate";
const SETTINGS_WRITE: &str = "settings:write";
const MAX_BODY: usize = 1024 * 1024;
const JSON: &str = "application/json";

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    projects: Vec<Project>,
    updated_at: Timestamp,
}

#[derive(Clone)]
pub(crate) struct Services {
    pub auth: Need<dyn SessionCheck>,
    pub env: Need<Env>,
    pub projects: Arc<Projects>,
    pub clones: Arc<Clones>,
}

fn answer(status: StatusCode, body: &impl serde::Serialize) -> Response {
    match talia_json::to_string(body) {
        Ok(body) => (status, [(header::CONTENT_TYPE, JSON)], body).into_response(),
        Err(error) => {
            tracing::error!(%error, "an answer could not be written");
            empty(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// No body and, as upstream's, no length.
fn empty(status: StatusCode) -> Response {
    let nothing = futures_util::stream::empty::<Result<Bytes, Infallible>>();
    (status, Body::from_stream(nothing)).into_response()
}

fn too_large() -> Response {
    let mut response = empty(StatusCode::PAYLOAD_TOO_LARGE);
    response.headers_mut().insert(
        header::CONNECTION,
        header::HeaderValue::from_static("close"),
    );
    response
}

async fn mutation(parts: &Parts, body: Body) -> Result<ProjectMutation, Response> {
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
    if length.is_some_and(|length| length > MAX_BODY) {
        return Err(too_large());
    }
    let bytes = to_bytes(body, MAX_BODY).await.map_err(|_| too_large())?;
    // Into an object first: serde would take an array for a struct too.
    talia_json::from_str::<Map<String, Value>>(&String::from_utf8_lossy(&bytes))
        .ok()
        .and_then(|object| ProjectMutation::deserialize(Value::Object(object)).ok())
        .ok_or_else(|| empty(StatusCode::BAD_REQUEST))
}

impl Services {
    fn trace_id(&self) -> String {
        self.env.get().uuids.v4().replace('-', "")
    }

    async fn session(&self, parts: &Parts) -> Result<ClientSession, Response> {
        self.auth.get().authenticate(parts).await
    }

    fn require(&self, session: &ClientSession, scope: &str) -> Result<(), Response> {
        if session.has_scope(scope) {
            return Ok(());
        }
        // `requiredScope` names what a client of an older server knows.
        let older = if scope == SETTINGS_WRITE {
            OPERATE
        } else {
            scope
        };
        Err(answer(
            StatusCode::FORBIDDEN,
            &json!({
                "_tag": "EnvironmentScopeRequiredError",
                "code": "insufficient_scope",
                "requiredScope": older,
                "requiredPermission": scope,
                "traceId": self.trace_id(),
            }),
        ))
    }

    fn failed(&self, status: StatusCode, tag: &str, code: &str, reason: &str) -> Response {
        answer(
            status,
            &json!({ "_tag": tag, "code": code, "reason": reason, "traceId": self.trace_id() }),
        )
    }

    fn internal(&self, reason: &str, error: &ProjectError) -> Response {
        tracing::error!(%error, reason, "a project request failed");
        let answer = self.failed(
            StatusCode::INTERNAL_SERVER_ERROR,
            "EnvironmentInternalError",
            "internal_error",
            reason,
        );
        said(answer, error)
    }

    async fn list(self, parts: Parts) -> Result<Response, Response> {
        let session = self.session(&parts).await?;
        self.require(&session, READ)?;
        let projects = self
            .projects
            .active()
            .await
            .map_err(|error| self.internal("project_snapshot_failed", &error))?;
        let snapshot = Snapshot {
            projects,
            updated_at: self.env.get().now(),
        };
        Ok(answer(StatusCode::OK, &snapshot))
    }

    async fn mutate(self, parts: Parts, body: Body) -> Result<Response, Response> {
        let session = self.session(&parts).await?;
        let mutation = mutation(&parts, body).await?;
        self.require(&session, OPERATE)?;
        // A project's scripts are settings the host runs.
        if rpc::changes_scripts(&mutation) {
            self.require(&session, SETTINGS_WRITE)?;
        }
        let refused = |reason| {
            self.failed(
                StatusCode::BAD_REQUEST,
                "EnvironmentRequestInvalidError",
                "invalid_request",
                reason,
            )
        };
        let clones = Arc::clone(&self.clones);
        let done = rpc::apply(Arc::clone(&self.projects), clones, mutation, None).await;
        match done.and_then(|row| {
            self.projects
                .hydrated(&row)
                .map_err(ProjectError::unreadable)
        }) {
            Ok(project) => Ok(answer(StatusCode::OK, &project)),
            Err(error @ ProjectError::Operation { .. }) => {
                Err(self.internal("project_mutation_failed", &error))
            }
            Err(error @ ProjectError::NotEmpty { .. }) => {
                Err(said(refused("project_not_empty"), &error))
            }
            Err(error) => Err(said(refused("invalid_command"), &error)),
        }
    }
}

/// The response with why, for whoever answers the request in this process.
fn said(mut response: Response, error: &ProjectError) -> Response {
    response.extensions_mut().insert(Reason(error.explained()));
    response
}

fn either(response: Result<Response, Response>) -> Response {
    response.unwrap_or_else(|refusal| refusal)
}

pub(crate) fn list_route(services: Services) -> MethodRouter {
    get(move |parts: Parts| {
        let services = services.clone();
        async move { either(services.list(parts).await) }
    })
}

pub(crate) fn mutate_route(services: Services) -> MethodRouter {
    post(move |parts: Parts, body: Body| {
        let services = services.clone();
        async move { either(services.mutate(parts, body).await) }
    })
}
