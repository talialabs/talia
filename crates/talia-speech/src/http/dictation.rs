//! The routes of dictation on this machine: its state, its models, its settings
//! and a recording to write down.

use std::sync::Arc;

use axum::http::request::Parts;
use axum::http::{Method, header};
use axum::response::IntoResponse;
use axum::routing::MethodFilter;
use serde::Deserialize;
use serde_json::json;
use talia_app::{ClientSession, Registry};
use talia_contracts::{AuthEnvironmentScope as Scope, SpeechModelUnloadTimeout};
use talia_prims::js;

use super::{Answered, Call, Refusal, Speech, ok, require, route};
use crate::catalog::{self, Model};
use crate::platform;
use crate::status;
use crate::upload;

/// The most a recording may be, as upstream takes it.
const UPLOAD_LIMIT: usize = 1 << 30;

impl Speech {
    fn status(&self) -> Answered {
        let settings = self.settings.get().current();
        ok(&status::status(&settings, &self.store()).map_err(Refusal::internal)?)
    }

    fn models(&self, session: &ClientSession, benchmarks: bool) -> Answered {
        let settings = self.settings.get().current();
        let paths = session.has_scope(Scope::FilesystemRead.as_str());
        ok(&status::models(&settings, &self.store(), benchmarks, paths))
    }

    async fn patch(&self, patch: serde_json::Value) -> Result<(), Refusal> {
        self.patcher
            .get()
            .patch(patch)
            .await
            .map_err(|error| Refusal::Internal(format!("{error:?}")))
    }

    /// Whether dictation could start now.
    fn installed(&self) -> Option<&'static Model> {
        let settings = self.settings.get().current();
        catalog::selected(&settings.speech_model_id).filter(|model| self.store().is_ready(model))
    }

    /// The session of a request that changes speech: it may write settings.
    async fn writer(&self, parts: &Parts) -> Result<ClientSession, Refusal> {
        let session = self.session(parts).await?;
        require(&session, Scope::SettingsWrite)?;
        Ok(session)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelRequest {
    model_id: String,
}

/// The session, the model a request names, and the scope, in upstream's order.
async fn named(speech: &Speech, call: Call) -> Result<(ClientSession, String), Refusal> {
    let session = speech.session(&call.parts).await?;
    let request = call.json::<ModelRequest>().await?;
    let id = js::trim(&request.model_id).to_owned();
    if id.is_empty() {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::SettingsWrite)?;
    Ok((session, id))
}

fn known(id: &str) -> Result<&'static Model, Refusal> {
    catalog::get(id).ok_or(Refusal::Invalid("invalid_command"))
}

async fn get_status(speech: Arc<Speech>, call: Call) -> Answered {
    speech.operator(&call.parts).await?;
    speech.status()
}

async fn get_models(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let benchmarks = match call.query("benchmarks").as_deref() {
        None => false,
        Some("1") => true,
        Some(_) => return Err(Refusal::Undecodable),
    };
    require(&session, Scope::OrchestrationOperate)?;
    speech.models(&session, benchmarks)
}

async fn select(speech: Arc<Speech>, call: Call) -> Answered {
    let (session, id) = named(&speech, call).await?;
    let model = known(&id)?;
    if !speech.store().is_ready(model) {
        return Err(Refusal::Invalid("invalid_command"));
    }
    speech.patch(json!({ "speechModelId": model.id })).await?;
    speech.models(&session, false)
}

/// No download runs here yet, so there is nothing to stop.
async fn cancel(speech: Arc<Speech>, call: Call) -> Answered {
    let (session, _) = named(&speech, call).await?;
    speech.models(&session, false)
}

/// Removes an installed model; when it was the selected one, another that is
/// installed takes its place.
async fn remove(speech: Arc<Speech>, call: Call) -> Answered {
    let (session, id) = named(&speech, call).await?;
    let model = known(&id)?;
    let store = speech.store();
    let was_selected = speech.installed().is_some_and(|used| used.id == model.id);
    store.remove(model).map_err(Refusal::internal)?;
    let next = || catalog::models().iter().find(|next| store.is_ready(next));
    if was_selected && let Some(next) = next() {
        speech.patch(json!({ "speechModelId": next.id })).await?;
    }
    speech.models(&session, false)
}

/// Downloading and linking a model: not on this server yet.
async fn unavailable(speech: Arc<Speech>, call: Call) -> Answered {
    let (_, id) = named(&speech, call).await?;
    known(&id)?;
    Err(Refusal::Invalid("speech_unavailable"))
}

async fn link(speech: Arc<Speech>, call: Call) -> Answered {
    #[derive(Deserialize)]
    struct LinkRequest {
        path: String,
    }
    let session = speech.session(&call.parts).await?;
    let request = call.json::<LinkRequest>().await?;
    if js::trim(&request.path).is_empty() || js::utf16_len(&request.path) > 4096 {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::SettingsWrite)?;
    require(&session, Scope::FilesystemRead)?;
    Err(Refusal::Invalid("speech_unavailable"))
}

/// Loads the model ahead of a recording. There is nothing to load it into.
async fn prepare(speech: Arc<Speech>, call: Call) -> Answered {
    speech.writer(&call.parts).await?;
    Err(Refusal::Invalid(match speech.installed() {
        None if platform::dictation_supported() => "invalid_command",
        _ => "speech_unavailable",
    }))
}

async fn unload(speech: Arc<Speech>, call: Call) -> Answered {
    speech.writer(&call.parts).await?;
    Ok(().into_response())
}

async fn acceleration(speech: Arc<Speech>, call: Call) -> Answered {
    #[derive(Deserialize)]
    struct Request {
        acceleration: String,
    }
    let session = speech.session(&call.parts).await?;
    let choice = call.json::<Request>().await?.acceleration;
    let graphics = choice.strip_prefix("gpu:").is_some_and(|name| {
        // `^gpu:.+`: the dot does not take a line's end.
        let first = name.chars().next();
        first.is_some_and(|c| !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
    });
    if !(choice == "auto" || choice == "cpu" || graphics && js::utf16_len(&choice) <= 500) {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::SettingsWrite)?;
    speech
        .patch(json!({ "speechAcceleration": choice }))
        .await?;
    speech.status()
}

async fn unload_timeout(speech: Arc<Speech>, call: Call) -> Answered {
    #[derive(Deserialize)]
    struct Request {
        timeout: SpeechModelUnloadTimeout,
    }
    let session = speech.session(&call.parts).await?;
    let timeout = call.json::<Request>().await?.timeout;
    require(&session, Scope::SettingsWrite)?;
    speech
        .patch(json!({ "speechModelUnloadTimeout": timeout }))
        .await?;
    speech.status()
}

/// A recording to write down: the upload is read and the model looked for, and
/// there is no engine to run it.
async fn transcribe(speech: Arc<Speech>, call: Call) -> Answered {
    speech.operator(&call.parts).await?;
    let length = call.parts.headers.get(header::CONTENT_LENGTH);
    let announced = length.and_then(|value| value.to_str().ok()?.parse::<u64>().ok());
    let invalid = || Refusal::Invalid("invalid_audio");
    if announced.is_some_and(|length| length > UPLOAD_LIMIT as u64) {
        return Err(invalid());
    }
    let body = call.bytes(UPLOAD_LIMIT).await.ok_or_else(invalid)?;
    upload::decode(&body).ok_or_else(invalid)?;
    if !platform::dictation_supported() {
        return Err(Refusal::Invalid("speech_unavailable"));
    }
    Err(Refusal::Invalid(match speech.installed() {
        None => "invalid_command",
        Some(_) => "speech_unavailable",
    }))
}

pub(super) fn register(app: &mut Registry, speech: &Arc<Speech>) {
    let get = MethodFilter::GET;
    let post = MethodFilter::POST;
    let mut read = |path: &str, handler| app.http(Method::GET, path, handler);
    read("/api/voice/status", route(speech, get, get_status));
    read("/api/voice/models", route(speech, get, get_models));
    let mut write = |path: &str, handler| app.http(Method::POST, path, handler);
    write("/api/voice/models/select", route(speech, post, select));
    write("/api/voice/models/cancel", route(speech, post, cancel));
    write("/api/voice/models/remove", route(speech, post, remove));
    write(
        "/api/voice/models/download",
        route(speech, post, unavailable),
    );
    write("/api/voice/models/link", route(speech, post, link));
    write("/api/voice/models/prepare", route(speech, post, prepare));
    write("/api/voice/models/unload", route(speech, post, unload));
    write("/api/voice/acceleration", route(speech, post, acceleration));
    write(
        "/api/voice/model-unload-timeout",
        route(speech, post, unload_timeout),
    );
    write("/api/voice/transcribe", route(speech, post, transcribe));
}
