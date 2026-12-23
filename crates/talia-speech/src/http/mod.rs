//! The `voice` routes (`http.ts`): the session first, then what is sent, then
//! the scope, as upstream refuses them.

mod cloud;
pub(crate) mod dictation;
mod sign_in;
mod synthesis;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicI64;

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

use crate::catalog::Catalog;
use crate::cleanup;
use crate::cloud::catalog::Catalogs;
use crate::cloud::net::Net;
use crate::cloud::sign_in::SignIns;
use crate::engine::install::{self, Archive, Engine, Installer};
use crate::engine::node::{Found, Node};
use crate::fetch::{Fetcher, Remote};
use crate::local::{self, LocalModels, Runtime};
use crate::m4a;
use crate::math::Formulas;
use crate::platform;
use crate::reading::Readers;
use crate::recognizer::Recognizer;
use crate::slot::Slot;
use crate::store::{Corrupt, Store};
use crate::streams::Streams;

/// The most a request that is JSON may be.
const JSON_LIMIT: usize = 1 << 20;

/// The name of the folder the reading library is installed into.
pub(crate) fn reading_folder(archives: &[Archive]) -> String {
    let (os, arch) = (platform::os(), platform::arch());
    let name = format!("audio-cpp-{}-{os}-{arch}", install::AUDIO_VERSION);
    install::named(&name, archives)
}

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
    /// Whether a test says that the engine is here.
    pub engine: bool,
    /// The folder a test gave as the installed engine.
    pub engine_root: Option<PathBuf>,
    /// A test's packages of the dictation engine.
    pub(crate) packages: Option<Vec<Archive>>,
    pub recognizer: Arc<Recognizer>,
    pub formulas: Arc<Formulas>,
    pub decoder: m4a::Decoder,
    /// A test's model that tidies dictation, instead of upstream's.
    pub tidier: Option<(Remote, Vec<Archive>)>,
    /// The models that read aloud, at work.
    pub readers: Arc<Readers>,
    /// When the model that finds silence may be asked for again.
    pub silence_retry: AtomicI64,
    pub node: Node,
    pub catalog: Catalog,
    /// Where other programs keep models.
    pub home: PathBuf,
    pub dictation: Arc<Slot>,
    pub synthesis: Arc<Slot>,
    pub local: LocalModels,
    pub installer: Arc<Installer>,
    pub corrupt: Corrupt,
    pub fetcher: Arc<Fetcher>,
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
    /// Something that failed with words for the user: a model that could not
    /// write, or a download.
    Detailed(String),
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
        Store::new(
            &self.options.get().state_dir,
            self.home.clone(),
            Arc::clone(&self.corrupt),
            Arc::clone(&self.env.get().uuids),
        )
    }

    /// Whether this server fetches what it lacks. One made for a test, with an
    /// engine or packages of its own, does not go to the registry.
    pub(crate) fn downloads(&self) -> bool {
        !self.engine && self.packages.is_none()
    }

    /// Where the model that tidies English dictation is, on the machines that
    /// can run it.
    pub(crate) fn tidier(&self, node: std::ffi::OsString) -> Option<cleanup::Place> {
        let (model, packages) = match &self.tidier {
            Some((model, packages)) => (model.clone(), packages.clone()),
            None => {
                let packages = install::onnx(platform::os(), platform::arch());
                (cleanup::model(), packages.filter(|_| self.downloads())?)
            }
        };
        let env = self.env.get();
        let state = &self.options.get().state_dir;
        let name = format!("onnxruntime-{}-{}", platform::os(), platform::arch());
        Some(cleanup::Place {
            node,
            host: state.join("speech").join("host"),
            directory: state.join("speech").join("cleanup"),
            model,
            runtime: Engine::new(
                state,
                install::named(&name, &packages),
                packages,
                Arc::clone(&env.uuids),
            ),
            fetcher: Arc::clone(&self.fetcher),
            clock: Arc::clone(&env.clock),
            uuids: Arc::clone(&env.uuids),
        })
    }

    /// The engine of dictation, where this server installs one.
    pub(crate) fn engine(&self) -> Option<Engine> {
        let packages = self.dictation_packages().filter(|_| !self.engine)?;
        let name = format!("dictation-0.6.0-{}-{}", platform::os(), platform::arch());
        let name = install::named(&name, &packages);
        Some(Engine::new(
            &self.options.get().state_dir,
            name,
            packages,
            Arc::clone(&self.env.get().uuids),
        ))
    }

    /// What the dictation engine is made of on this machine.
    pub(crate) fn dictation_packages(&self) -> Option<Vec<Archive>> {
        self.packages.clone().or_else(install::dictation)
    }

    /// Where the dictation engine's packages are once they are installed.
    pub(crate) fn engine_root(&self) -> Option<PathBuf> {
        self.engine_root
            .clone()
            .or_else(|| Some(self.engine()?.root()))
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

    /// Whether dictation on this machine is worth offering, as far as can be
    /// said without running anything.
    pub(crate) fn may_dictate(&self) -> bool {
        platform::unsupported_reason().is_none() && (self.engine || self.node.present())
    }

    /// The Node.js that runs a model here, or why there is none.
    pub(crate) async fn node_program(&self) -> Result<std::ffi::OsString, String> {
        Ok(self.checked_node().await?.program)
    }

    async fn checked_node(&self) -> Result<Found, String> {
        let folder = &self.options.get().state_dir;
        self.node.check(self.env.get().clock.as_ref(), folder).await
    }

    /// Why this server does not write speech down itself, if it does not: its
    /// machine, as upstream says, or that it has no Node.js to run a model.
    pub(crate) async fn unsupported_reason(&self) -> Option<String> {
        if let Some(reason) = platform::unsupported_reason() {
            return Some(reason);
        }
        if self.engine {
            return None;
        }
        self.node_program().await.err()
    }

    /// The library local models read aloud on, where there is one.
    pub(crate) fn runtime(&self) -> Option<Runtime> {
        let library = platform::reading_library()?;
        let engine = Engine::new(
            &self.options.get().state_dir,
            reading_folder(&library.archives),
            library.archives,
            Arc::clone(&self.env.get().uuids),
        );
        Some(Runtime {
            engine,
            library: library.path,
            backend: library.backend,
        })
    }

    /// Why no local model can read aloud here, if none can: the machine, as
    /// upstream says, the Node.js to run a model with, or its glibc, which
    /// upstream checks too.
    pub(crate) async fn silent_reason(&self) -> Option<String> {
        if let Some(reason) = local::unsupported_platform() {
            return Some(reason);
        }
        if self.engine {
            return None;
        }
        match self.checked_node().await {
            Ok(node) => {
                let minimum = platform::reading_library()?.minimum_glibc;
                platform::glibc_too_old(node.glibc.as_deref(), minimum)
            }
            Err(unfit) => Some(format!("Local speech models cannot run here: {unfit}.")),
        }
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
            Refusal::Detailed(detail) => {
                tracing::error!(%detail, "a speech request failed");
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
