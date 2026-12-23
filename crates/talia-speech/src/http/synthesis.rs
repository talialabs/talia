//! The routes of reading aloud: what may read, a text to speak, when its words
//! come, and the audio.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::MethodFilter;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_app::{BodyDeadline, Registry};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::js;

use super::{Answered, Call, Refusal, Speech, no_content, ok, require, route};
use crate::cloud::synthesize::{self, Request};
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
            let source = cloud::credential(&settings, provider);
            let secrets = speech.secrets.get().map(Arc::as_ref);
            Some(cloud::resolve_key(source, secrets).await?)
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

/// The checks of `SpeechSynthesisRequest`.
fn valid(request: &Request) -> bool {
    let length =
        |text: &str, least: usize, most: usize| (least..=most).contains(&js::utf16_len(text));
    length(&request.text, 1, MAX_TEXT)
        && length(&request.model, 0, 160)
        && length(&request.voice, 0, 160)
        && (0.7..=1.5).contains(&request.speed)
        && length(&request.language, 2, 16)
}

/// Starts reading a text, and answers with the token of its audio.
async fn stream(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let voice = Voice::named(&call.provider)?;
    let request = call.json::<Request>().await?;
    if !valid(&request) {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::OrchestrationOperate)?;
    let provider = match voice {
        Voice::Local => return Err(Refusal::Synthesis("local", "missing-model")),
        Voice::Cloud(provider) => provider,
    };
    let env = speech.env.get();
    // Speech from the middle of a text, when the text goes that far.
    let from = request.from.and_then(|from| usize::try_from(from).ok());
    let from = from.filter(|from| *from > 0 && *from < js::utf16_len(&request.text));
    let reading = Arc::clone(&speech);
    let token = speech
        .streams
        .start(env.uuids.v4(), Arc::clone(&env.clock), from, |out| {
            synthesize::read(reading, provider, request, out)
        })
        .await
        .map_err(|reason| Refusal::Synthesis(provider.as_str(), reason))?;
    ok(&json!({ "token": token }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TimingsRequest {
    token: String,
    after: usize,
    #[serde(default)]
    levels_after: Option<usize>,
}

async fn timings(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let request = call.json::<TimingsRequest>().await?;
    require(&session, Scope::OrchestrationOperate)?;
    let clock = Arc::clone(&speech.env.get().clock);
    let timings = speech.streams.timings(
        &request.token,
        request.after,
        request.levels_after,
        clock.as_ref(),
    );
    ok(&timings.await)
}

/// The audio of a stream. Its token opens it without a session: an audio
/// element cannot send one.
async fn audio(speech: Arc<Speech>, call: Call) -> Answered {
    // `at`, in seconds, starts the audio there for players that cannot seek.
    let at = call.query("at").and_then(|at| {
        let at = js::trim(&at);
        let at = if at.is_empty() { Ok(0.0) } else { at.parse() };
        at.ok().filter(|at: &f64| at.is_finite() && *at >= 0.0)
    });
    let clock = Arc::clone(&speech.env.get().clock);
    let stream = call
        .query("token")
        .and_then(|token| speech.streams.read(&token, at, clock));
    let Some(stream) = stream else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    // A player that is paused stops reading.
    BodyDeadline::allow_pauses_for(&call.parts.extensions);
    // `no-transform` keeps proxies from holding the live stream back.
    let headers = [
        (header::CONTENT_TYPE, "audio/mpeg"),
        (header::CACHE_CONTROL, "no-store, no-transform"),
    ];
    Ok((headers, Body::from_stream(stream)).into_response())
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

/// The words of formulas, for clients that cannot say them themselves (the web
/// app can). There is no rule engine here, so each is read as its TeX, which
/// is what upstream answers when its engine fails.
async fn math(speech: Arc<Speech>, call: Call) -> Answered {
    #[derive(Deserialize)]
    struct Formula {
        tex: String,
        #[expect(dead_code, reason = "only a rule engine says one differently")]
        display: bool,
    }
    #[derive(Deserialize)]
    struct Request {
        formulas: Vec<Formula>,
        language: String,
    }
    let session = speech.session(&call.parts).await?;
    let request = call.json::<Request>().await?;
    let formulas = &request.formulas;
    if formulas.len() > 1000
        || formulas
            .iter()
            .any(|formula| js::utf16_len(&formula.tex) > 32_000)
        || !(2..=16).contains(&js::utf16_len(&request.language))
    {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::OrchestrationOperate)?;
    ok(&json!({ "words": vec![(); formulas.len()] }))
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
    write("/api/voice/synthesis/math", route(speech, post, math));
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
