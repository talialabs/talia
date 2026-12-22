//! The routes of reading aloud: what may read, a text to speak, when its words
//! come, and the audio.

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use axum::response::IntoResponse;
use axum::routing::MethodFilter;
use serde::Deserialize;
use serde_json::Value;
use talia_app::Registry;
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::js;

use super::{Answered, Call, Refusal, Speech, no_content, ok, require, route};
use crate::cloud::{self, Provider};
use crate::local;

/// `SPEECH_SYNTHESIS_MAX_TEXT`.
const MAX_TEXT: usize = 32_000;

/// Who speaks: a model on this machine, or a provider.
#[derive(Clone, Copy)]
enum Voice {
    Local,
    Cloud(Provider),
}

impl Voice {
    fn named(name: &str) -> Result<Self, Refusal> {
        if name == "local" {
            return Ok(Self::Local);
        }
        // OpenAI only writes down.
        Provider::named(name)
            .filter(|provider| *provider != Provider::Openai)
            .map(Self::Cloud)
            .ok_or(Refusal::Undecodable)
    }
}

async fn catalog(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let voice = Voice::named(&call.provider)?;
    require(&session, Scope::OrchestrationOperate)?;
    match voice {
        Voice::Local => ok(&local::catalog()),
        Voice::Cloud(provider) => {
            let models = voices(&speech, provider).await;
            let models = models.as_ref().map(|models| models.as_slice());
            ok(&cloud::synthesis_catalog(
                provider,
                models.map_err(|reason| *reason),
            ))
        }
    }
}

/// The provider's models, with the key where it takes one to list them.
async fn voices(speech: &Speech, provider: Provider) -> Result<Arc<Vec<Value>>, &'static str> {
    let key = match provider {
        Provider::Openrouter => None,
        _ => {
            let settings = speech.settings.get().current();
            Some(cloud::resolve_key(cloud::credential(&settings, provider))?)
        }
    };
    let clock = Arc::clone(&speech.env.get().clock);
    let listed = speech
        .catalogs
        .voices(&speech.net, clock.as_ref(), provider, key.as_deref());
    listed.await
}

async fn local_catalog(speech: Arc<Speech>, call: Call) -> Answered {
    speech.operator(&call.parts).await?;
    ok(&local::catalog())
}

#[derive(Deserialize)]
struct SynthesisRequest {
    text: String,
    model: String,
    voice: String,
    speed: f64,
    language: String,
}

impl SynthesisRequest {
    fn valid(&self) -> bool {
        let length =
            |text: &str, least: usize, most: usize| (least..=most).contains(&js::utf16_len(text));
        length(&self.text, 1, MAX_TEXT)
            && length(&self.model, 0, 160)
            && length(&self.voice, 0, 160)
            && (0.7..=1.5).contains(&self.speed)
            && length(&self.language, 2, 16)
    }
}

/// Starts reading a text. Nothing here can speak yet.
async fn stream(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let voice = Voice::named(&call.provider)?;
    let request = call.json::<SynthesisRequest>().await?;
    if !request.valid() {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::OrchestrationOperate)?;
    let refusal = match voice {
        Voice::Local => Refusal::Synthesis("local", "missing-model"),
        Voice::Cloud(provider) => {
            let settings = speech.settings.get().current();
            let reason = if provider == Provider::Openrouter && request.model.is_empty() {
                "model-unavailable"
            } else if cloud::credential(&settings, provider).is_none() {
                "missing-key"
            } else {
                "unavailable"
            };
            Refusal::Synthesis(provider.as_str(), reason)
        }
    };
    Err(refusal)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TimingsRequest {
    token: String,
    after: u64,
    #[serde(default)]
    levels_after: Option<u64>,
}

/// No stream exists, so every token's has ended.
async fn timings(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let request = call.json::<TimingsRequest>().await?;
    require(&session, Scope::OrchestrationOperate)?;
    tracing::trace!(
        token = request.token.len(),
        after = request.after,
        levels_after = request.levels_after,
        "timings of a stream that is gone"
    );
    ok(&serde_json::json!({ "words": [], "done": true }))
}

/// The audio of a stream, which its token opens without a session.
async fn audio(_: Arc<Speech>, _: Call) -> Answered {
    Ok(StatusCode::NOT_FOUND.into_response())
}

#[derive(Deserialize)]
struct Prepare {
    model: String,
}

/// Loads a local model ahead of reading. None is installed.
async fn prepare(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let request = call.json::<Prepare>().await?;
    if js::utf16_len(&request.model) > 160 {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::OrchestrationOperate)?;
    no_content()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelRequest {
    model_id: String,
}

/// The local model a change is about, once the session may make it.
async fn named(speech: &Speech, call: Call) -> Result<String, Refusal> {
    let session = speech.session(&call.parts).await?;
    let id = call.json::<ModelRequest>().await?.model_id;
    if !(1..=160).contains(&js::utf16_len(&id)) {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::SettingsWrite)?;
    Ok(id)
}

/// Downloading a local model: not on this server yet.
async fn download(speech: Arc<Speech>, call: Call) -> Answered {
    let id = named(&speech, call).await?;
    Err(Refusal::Invalid(if local::knows(&id) {
        "speech_unavailable"
    } else {
        "invalid_command"
    }))
}

/// Nothing downloads, so there is nothing to stop.
async fn cancel(speech: Arc<Speech>, call: Call) -> Answered {
    named(&speech, call).await?;
    ok(&local::catalog())
}

/// Nothing is installed, so there is nothing to remove.
async fn remove(speech: Arc<Speech>, call: Call) -> Answered {
    let id = named(&speech, call).await?;
    if !local::knows(&id) {
        return Err(Refusal::Invalid("invalid_command"));
    }
    ok(&local::catalog())
}

pub(super) fn register(app: &mut Registry, speech: &Arc<Speech>) {
    let get = MethodFilter::GET;
    let post = MethodFilter::POST;
    let mut read = |path: &str, handler| app.http(Method::GET, path, handler);
    read(
        "/api/voice/synthesis/local/models",
        route(speech, get, local_catalog),
    );
    read(
        "/api/voice/synthesis/{provider}/models",
        route(speech, get, catalog),
    );
    read("/api/voice/synthesis/audio", route(speech, get, audio));
    let mut write = |path: &str, handler| app.http(Method::POST, path, handler);
    write(
        "/api/voice/synthesis/{provider}/stream",
        route(speech, post, stream),
    );
    write("/api/voice/synthesis/timings", route(speech, post, timings));
    write(
        "/api/voice/synthesis/local/prepare",
        route(speech, post, prepare),
    );
    write(
        "/api/voice/synthesis/local/models/download",
        route(speech, post, download),
    );
    write(
        "/api/voice/synthesis/local/models/cancel",
        route(speech, post, cancel),
    );
    write(
        "/api/voice/synthesis/local/models/remove",
        route(speech, post, remove),
    );
}
