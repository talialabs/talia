//! The `voice` routes (`http.ts`): the session first, then what is sent, then
//! the scope, as upstream refuses them.

mod cloud;
mod dictation;
mod sign_in;
mod synthesis;

use std::sync::Arc;

use axum::body::{self, Body};
use axum::extract::{RawPathParams, Request};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, MethodRouter, on};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use talia_app::{ClientSession, Environment, Need, Registry, ServerOptions, Want};
use talia_auth::SessionCheck;
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_kernel::{Env, SecretReader, SettingsReader, SettingsWriter, TranscriptCleanup};
use talia_prims::Random;

use crate::cloud::catalog::Catalogs;
use crate::cloud::net::Net;
use crate::cloud::sign_in::SignIns;
use crate::platform;
use crate::store::Store;
use crate::streams::Streams;

/// The most a request that is JSON may be.
const JSON_LIMIT: usize = 1 << 20;

/// What the routes and the socket work with.
pub(crate) struct Speech {
    pub auth: Need<dyn SessionCheck>,
    pub env: Need<Env>,
    pub options: Need<ServerOptions>,
    pub settings: Need<dyn SettingsReader>,
    /// What reads a key that a setting names in a secret provider.
    pub secrets: Want<dyn SecretReader>,
    pub writer: Want<dyn SettingsWriter>,
    pub net: Net,
    pub catalogs: Catalogs,
    /// Whether an engine here writes speech down. None does yet.
    pub engine: bool,
    pub cleanup: Want<dyn TranscriptCleanup>,
    pub streams: Streams,
    pub sign_ins: SignIns,
    /// What a sign-in's secrets are drawn from.
    pub random: Arc<dyn Random>,
    /// Whose name a key made by signing in carries.
    pub environment: Want<dyn Environment>,
}

/// Why a request is not answered with what it asked for.
pub(crate) enum Refusal {
    /// `talia-auth`'s answer to a request without a session.
    Session(Response),
    /// What was sent is not what the route takes: 400 with nothing.
    Undecodable,
    Scope(Scope),
    /// `EnvironmentRequestInvalidError`, by its reason.
    Invalid(&'static str),
    /// `CloudSpeechError`.
    Cloud(&'static str, &'static str),
    /// `SpeechSynthesisError`.
    Synthesis(&'static str, &'static str),
    /// Something of this server's own failed. It goes to the log, not the wire.
    Internal(String),
    /// A model that could not write, with what it says for the user.
    Generation(String),
    /// `OpenRouterSignInError`, by its reason.
    SignIn(&'static str),
}

impl Refusal {
    pub(crate) fn internal(error: impl std::fmt::Display) -> Self {
        Self::Internal(error.to_string())
    }
}

pub(crate) type Answered = Result<Response, Refusal>;

/// The longest recording taken (`MAX_TRANSCRIBE_BODY_BYTES`).
const UPLOAD_LIMIT: usize = 1 << 30;

/// A request, with the provider its path names.
pub(crate) struct Call {
    pub parts: Parts,
    body: Body,
    pub provider: String,
}

impl Call {
    /// The first value of a query parameter.
    pub(crate) fn query(&self, name: &str) -> Option<String> {
        let query = self.parts.uri.query()?;
        url::form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    /// The body, up to `limit` bytes.
    pub(crate) async fn bytes(self, limit: usize) -> Option<body::Bytes> {
        body::to_bytes(self.body, limit).await.ok()
    }

    /// A recording. One that says it is too long is refused before it is read
    /// (`http.ts`, `bodyLimit`).
    pub(crate) async fn recording(self) -> Result<body::Bytes, Refusal> {
        let length = self.parts.headers.get(header::CONTENT_LENGTH);
        let announced = length.and_then(|value| value.to_str().ok()?.parse::<u64>().ok());
        let too_long = announced.is_some_and(|length| length > UPLOAD_LIMIT as u64);
        let body = if too_long {
            None
        } else {
            self.bytes(UPLOAD_LIMIT).await
        };
        body.ok_or(Refusal::Invalid("invalid_audio"))
    }

    pub(crate) async fn json<T: DeserializeOwned>(self) -> Result<T, Refusal> {
        let body = self.bytes(JSON_LIMIT).await.ok_or(Refusal::Undecodable)?;
        serde_json::from_slice(&body).map_err(|_| Refusal::Undecodable)
    }
}

/// A 200 with `body` as `JSON.stringify` writes it.
pub(crate) fn ok(body: &impl Serialize) -> Answered {
    written(StatusCode::OK, body)
}

fn written(status: StatusCode, body: &impl Serialize) -> Answered {
    let body = talia_json::to_string(body).map_err(Refusal::internal)?;
    let headers = [(header::CONTENT_TYPE, "application/json")];
    Ok((status, headers, body).into_response())
}

/// A success with nothing to say.
pub(crate) fn no_content() -> Answered {
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub(crate) fn require(session: &ClientSession, scope: Scope) -> Result<(), Refusal> {
    if session.has_scope(scope.as_str()) {
        Ok(())
    } else {
        Err(Refusal::Scope(scope))
    }
}

impl Speech {
    pub(crate) fn store(&self) -> Store {
        Store::new(&self.options.get().state_dir)
    }

    /// Changes settings, as `server.updateSettings` with a `patch` does.
    pub(crate) async fn patch(&self, patch: serde_json::Value) -> Result<(), Refusal> {
        let none = || Refusal::Internal("the settings cannot be written".to_owned());
        let writer = self.writer.get().ok_or_else(none)?;
        let written = writer.update(patch).await;
        written.map_err(|error| Refusal::Internal(format!("{error:?}")))?;
        Ok(())
    }

    /// The request's session.
    pub(crate) async fn session(&self, parts: &Parts) -> Result<ClientSession, Refusal> {
        self.auth
            .get()
            .authenticate(parts)
            .await
            .map_err(Refusal::Session)
    }

    /// The session of a request that only reads or speaks, which upstream lets
    /// those who may operate do.
    pub(crate) async fn operator(&self, parts: &Parts) -> Result<ClientSession, Refusal> {
        let session = self.session(parts).await?;
        require(&session, Scope::OrchestrationOperate)?;
        Ok(session)
    }

    /// Why this server does not write speech down itself, if it does not: its
    /// machine, as upstream says, or that no engine is built in yet.
    pub(crate) fn unsupported_reason(&self) -> Option<String> {
        let missing = || (!self.engine).then(|| "this server has no speech engine yet".to_owned());
        platform::unsupported_reason().or_else(missing)
    }

    fn trace_id(&self) -> String {
        self.env.get().uuids.v4().replace('-', "")
    }

    fn refuse(&self, refusal: Refusal) -> Response {
        let (status, body) = match refusal {
            Refusal::Session(response) => return response,
            Refusal::Undecodable => return StatusCode::BAD_REQUEST.into_response(),
            Refusal::Scope(scope) => {
                // The nearest name older clients know, and its own.
                let known = match scope {
                    Scope::OrchestrationRead | Scope::FilesystemRead => Scope::OrchestrationRead,
                    _ => Scope::OrchestrationOperate,
                };
                let body = json!({
                    "_tag": "EnvironmentScopeRequiredError",
                    "code": "insufficient_scope",
                    "requiredScope": known.as_str(),
                    "requiredPermission": scope.as_str(),
                    "traceId": self.trace_id(),
                });
                (StatusCode::FORBIDDEN, body)
            }
            Refusal::Invalid(reason) => {
                let body = json!({
                    "_tag": "EnvironmentRequestInvalidError",
                    "code": "invalid_request",
                    "reason": reason,
                    "traceId": self.trace_id(),
                });
                (StatusCode::BAD_REQUEST, body)
            }
            Refusal::Cloud(provider, reason) => {
                let body = json!({
                    "_tag": "CloudSpeechError",
                    "provider": provider,
                    "reason": reason,
                });
                (StatusCode::UNPROCESSABLE_ENTITY, body)
            }
            Refusal::Synthesis(provider, reason) => {
                let body = json!({
                    "_tag": "SpeechSynthesisError",
                    "provider": provider,
                    "reason": reason,
                });
                (StatusCode::UNPROCESSABLE_ENTITY, body)
            }
            Refusal::Generation(detail) => {
                tracing::error!(%detail, "a transcript was not cleaned up");
                let body = json!({
                    "_tag": "EnvironmentInternalError",
                    "code": "internal_error",
                    "reason": "internal_error",
                    "detail": detail,
                    "traceId": self.trace_id(),
                });
                (StatusCode::INTERNAL_SERVER_ERROR, body)
            }
            Refusal::SignIn(reason) => {
                let body = json!({ "_tag": "OpenRouterSignInError", "reason": reason });
                (StatusCode::UNPROCESSABLE_ENTITY, body)
            }
            Refusal::Internal(error) => {
                tracing::error!(%error, "a speech request failed");
                let body = json!({
                    "_tag": "EnvironmentInternalError",
                    "code": "internal_error",
                    "reason": "internal_error",
                    "traceId": self.trace_id(),
                });
                (StatusCode::INTERNAL_SERVER_ERROR, body)
            }
        };
        written(status, &body).unwrap_or_else(|_| status.into_response())
    }
}

/// A route that `handler` answers.
fn route<H, Fut>(speech: &Arc<Speech>, method: MethodFilter, handler: H) -> MethodRouter
where
    H: Fn(Arc<Speech>, Call) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Answered> + Send + 'static,
{
    let speech = Arc::clone(speech);
    on(method, move |params: RawPathParams, request: Request| {
        let (speech, handler) = (Arc::clone(&speech), handler.clone());
        let provider = params
            .iter()
            .find(|(key, _)| *key == "provider")
            .map(|(_, value)| value.to_owned());
        async move {
            let (parts, body) = request.into_parts();
            let call = Call {
                parts,
                body,
                provider: provider.unwrap_or_default(),
            };
            match handler(Arc::clone(&speech), call).await {
                Ok(answer) => answer,
                Err(refusal) => speech.refuse(refusal),
            }
        }
    })
}

/// Records every route of the `voice` group.
pub(crate) fn register(app: &mut Registry, speech: &Arc<Speech>) {
    dictation::register(app, speech);
    cloud::register(app, speech);
    synthesis::register(app, speech);
    sign_in::register(app, speech);
}
