//! `POST /api/talia/reports` lists the reports with their exact public text,
//! `POST /api/talia/reports/send` sends one. `POST /api/talia/report-box/look`,
//! `/check` and `/send` are for the issue a person reads in the app's report
//! box, and `/write` has it written by a model without tools. Upstream has no
//! such routes.
//!
//! They answer talia's app for the desktop only. The sessions of this
//! program's commands, of agents (`/mcp`) and of browsers are refused, a
//! browser's because an agent can run code in a page that is signed in. **This
//! keeps out tools and mistakes, not a program that makes itself a sign-in as
//! the app does**: whoever runs as the machine's user can do that, and can also
//! use that user's GitHub without talia.

use std::sync::Arc;

use axum::Json;
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_auth::SessionCheck;
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_kernel::ReportModel;
use talia_model::ModelSelection;
use talia_store::Store;

use crate::{Sender, Shown};

/// More than the longest report as JSON.
const MOST: usize = 64 * 1024;
/// What a person wrote, with the titles of the open issues.
const MOST_ASKED: usize = 512 * 1024;
const SESSION: &str = "SELECT method, client_device_type, subject FROM auth_sessions
  WHERE session_id = ?1";
/// The subject of agents that sign in at `/mcp` (`talia-auth`).
const AGENT: &str = "mcp-client";

#[derive(Clone)]
pub struct Reports {
    pub sender: Arc<Sender>,
    pub auth: Need<dyn SessionCheck>,
    pub store: Need<Store>,
    pub model: Want<dyn ReportModel>,
}

/// What the app asks a model without tools.
#[derive(Deserialize)]
struct Asked {
    selection: ModelSelection,
    prompt: String,
}

fn refused() -> Response {
    let why = json!({
        "_tag": "ReportsForbiddenError",
        "message": "Reports are sent by a press in talia's desktop app, and by nothing else.",
    });
    (StatusCode::FORBIDDEN, Json(why)).into_response()
}

impl Reports {
    /// Only a session of the desktop app gets further.
    async fn only_the_app(&self, parts: &Parts, scope: Scope) -> Result<(), Response> {
        let session = self.auth.get().authenticate_for(parts, scope).await?;
        let id = session.session_id;
        let read = self.store.get().read(move |conn| {
            let mut statement = conn.prepare_cached(SESSION)?;
            let mut rows = statement.query([id])?;
            let Some(row) = rows.next()? else {
                return Ok(false);
            };
            let (method, device, subject): (String, String, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            Ok::<_, talia_store::Error>(
                method != "browser-session-cookie" && device == "desktop" && subject != AGENT,
            )
        });
        match read.await {
            Ok(true) => Ok(()),
            Ok(false) => Err(refused()),
            Err(error) => {
                tracing::warn!(%error, "a session could not be read");
                Err(StatusCode::INTERNAL_SERVER_ERROR.into_response())
            }
        }
    }

    pub async fn list(&self, request: Request) -> Response {
        let (parts, _) = request.into_parts();
        if let Err(refusal) = self.only_the_app(&parts, Scope::OrchestrationRead).await {
            return refusal;
        }
        match self.sender.list().await {
            Ok(answer) => Json(answer).into_response(),
            Err(error) => {
                tracing::warn!(%error, "the reports could not be listed");
                let why = json!({
                    "_tag": "ReportsUnreadError",
                    "message": "The reports could not be read.",
                });
                (StatusCode::INTERNAL_SERVER_ERROR, Json(why)).into_response()
            }
        }
    }

    /// The JSON the app sent, and nothing that a page of another site can send.
    async fn read<T: DeserializeOwned>(
        &self,
        request: Request,
        scope: Scope,
        most: usize,
    ) -> Result<T, Response> {
        let (parts, body) = request.into_parts();
        self.only_the_app(&parts, scope).await?;
        // A page of another site cannot send this type without being asked.
        let kind = parts.headers.get(header::CONTENT_TYPE);
        if !kind.is_some_and(|it| it.as_bytes().starts_with(b"application/json")) {
            return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response());
        }
        let Ok(body) = axum::body::to_bytes(body, most).await else {
            return Err(StatusCode::PAYLOAD_TOO_LARGE.into_response());
        };
        serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST.into_response())
    }

    pub async fn send(&self, request: Request) -> Response {
        let shown = match self
            .read::<Shown>(request, Scope::OrchestrationOperate, MOST)
            .await
        {
            Ok(shown) => shown,
            Err(refusal) => return refusal,
        };
        let sender = Arc::clone(&self.sender);
        to_the_end(async move { sender.send(shown).await }).await
    }

    /// What an agent that writes such an issue is told of talia.
    pub async fn look(&self, request: Request) -> Response {
        let (parts, _) = request.into_parts();
        if let Err(refusal) = self.only_the_app(&parts, Scope::OrchestrationRead).await {
            return refusal;
        }
        Json(self.sender.look().await).into_response()
    }

    /// The fields of an issue from a person's words, by a model that is given no
    /// tools: `{answer}`, or `{why}`. It files nothing. When the app stops
    /// waiting, the model is stopped.
    pub async fn write(&self, request: Request) -> Response {
        let asked = self.read::<Asked>(request, Scope::OrchestrationOperate, MOST_ASKED);
        let Asked { selection, prompt } = match asked.await {
            Ok(asked) => asked,
            Err(refusal) => return refusal,
        };
        let Some(model) = self.model.get() else {
            return Json(json!({ "why": "This server has no models that write." })).into_response();
        };
        Json(match model.write(selection, prompt).await {
            Ok(answer) => json!({ "answer": answer }),
            Err(why) => json!({ "why": why }),
        })
        .into_response()
    }

    /// What there is to change in the issue before it can be filed.
    pub async fn check(&self, request: Request) -> Response {
        match self
            .read::<Shown>(request, Scope::OrchestrationRead, MOST)
            .await
        {
            Ok(shown) => Json(self.sender.check(shown).await).into_response(),
            Err(refusal) => refusal,
        }
    }

    pub async fn send_box(&self, request: Request) -> Response {
        let shown = match self
            .read::<Shown>(request, Scope::OrchestrationOperate, MOST)
            .await
        {
            Ok(shown) => shown,
            Err(refusal) => return refusal,
        };
        let sender = Arc::clone(&self.sender);
        to_the_end(async move { sender.send_box(shown).await }).await
    }
}

/// The press is over when the window is gone, sending is not: a report must not
/// stay between noted and sent.
async fn to_the_end(sending: impl Future<Output = Value> + Send + 'static) -> Response {
    let sent = tokio::spawn(sending).await;
    let sent = sent.unwrap_or_else(
        |_| json!({ "sent": false, "why": "It is not known whether the report was sent." }),
    );
    Json(sent).into_response()
}
