//! The routes of reading aloud: what may read, a text to speak, when its words
//! come, and the audio.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::MethodFilter;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use talia_app::{BodyDeadline, ClientSession, Registry};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::js;

use super::{Answered, Call, Refusal, Speech, no_content, ok, require, route};
use crate::cloud::synthesize::{self, Request};
use crate::cloud::{self, Provider};
use crate::engine::install::{self, Engine};
use crate::local;
use crate::math;
use crate::reading;
use crate::slot::Outcome;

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

impl Speech {
    /// The local models as `session` may see them.
    async fn local_models(&self, session: &ClientSession) -> Value {
        let (runtime, store) = (self.runtime(), self.store());
        let looked = local::Looked {
            models: &self.local,
            store: &store,
            runtime: runtime.as_ref(),
            transfer: self.synthesis.transfer(),
            unavailable: self.silent_reason().await,
            paths: session.has_scope(Scope::FilesystemRead.as_str()),
        };
        looked.catalog()
    }

    /// The install of the word timing model, for a provider that estimates
    /// words; nothing where local models cannot run.
    pub(crate) async fn word_timing(&self) -> Option<Value> {
        if self.silent_reason().await.is_some() {
            return None;
        }
        let (runtime, store) = (self.runtime(), self.store());
        let looked = local::Looked {
            models: &self.local,
            store: &store,
            runtime: runtime.as_ref(),
            transfer: self.synthesis.transfer(),
            unavailable: None,
            paths: false,
        };
        looked.word_timing()
    }
}

async fn catalog(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let voice = Voice::named(&call.provider)?;
    require(&session, Scope::OrchestrationOperate)?;
    match voice {
        Voice::Local => ok(&speech.local_models(&session).await),
        Voice::Cloud(provider) => {
            let models = voices(&speech, provider).await;
            let models = models.as_ref().map(|models| models.as_slice());
            let models = models.map_err(|reason| *reason);
            let timing = speech.word_timing().await;
            ok(&cloud::synthesis_catalog(provider, models, || timing))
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
    let session = speech.operator(&call.parts).await?;
    ok(&speech.local_models(&session).await)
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
    let name = match voice {
        Voice::Local => "local",
        Voice::Cloud(provider) => provider.as_str(),
    };
    let env = speech.env.get();
    // Speech from the middle of a text, when the text goes that far.
    let from = request.from.and_then(|from| usize::try_from(from).ok());
    let from = from.filter(|from| *from > 0 && *from < js::utf16_len(&request.text));
    let reading = Arc::clone(&speech);
    let timing = Arc::clone(&speech);
    let (text, language) = (request.text.clone(), request.language.clone());
    let token = speech
        .streams
        .start(
            env.uuids.v4(),
            Arc::clone(&env.clock),
            from,
            |out| async move {
                match voice {
                    Voice::Local => reading::read(reading, request, out).await,
                    Voice::Cloud(provider) => {
                        synthesize::read(reading, provider, request, out).await
                    }
                }
            },
            |timed| reading::time(timing, text, language, timed),
        )
        .await
        .map_err(|reason| Refusal::Synthesis(name, reason))?;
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

/// Loads an installed local model ahead of reading. A client that leaves does
/// not stop the load, which a reading may be waiting on.
async fn prepare(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let request = call.json::<Prepare>().await?;
    if js::utf16_len(&request.model) > 160 {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::OrchestrationOperate)?;
    let loading = tokio::spawn(reading::prepare(Arc::clone(&speech), request.model));
    loading.await.map_err(Refusal::internal)?;
    no_content()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelRequest {
    model_id: String,
}

/// The local model a change is about, once the session may make it.
async fn named(speech: &Speech, call: Call) -> Result<(ClientSession, String), Refusal> {
    let session = speech.session(&call.parts).await?;
    let id = call.json::<ModelRequest>().await?.model_id;
    if !(1..=160).contains(&js::utf16_len(&id)) {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::SettingsWrite)?;
    Ok((session, id))
}

fn unknown() -> Refusal {
    Refusal::Invalid("invalid_command")
}

/// Downloads a local model and, with the first one, the library it runs on;
/// answers when that ends.
async fn fetch(speech: &Speech, id: &str) -> Result<(), Refusal> {
    let files = speech.local.files(id).ok_or_else(unknown)?;
    let unavailable = || Refusal::Invalid("speech_unavailable");
    let runtime = speech.runtime().ok_or_else(unavailable)?;
    if speech.silent_reason().await.is_some() {
        return Err(unavailable());
    }
    let job = local::Job {
        store: speech.store(),
        files,
        runtime,
        installer: Arc::clone(&speech.installer),
        fetcher: Arc::clone(&speech.fetcher),
    };
    let size = job.runtime_size();
    let started = speech
        .synthesis
        .download(id, size, |transfer| job.run(transfer));
    let transfer = started.ok_or(Refusal::Invalid("speech_busy"))?;
    match transfer.outcome().await {
        Outcome::Installed | Outcome::Cancelled => Ok(()),
        Outcome::Failed(Some(detail), log) => {
            tracing::error!(error = %log, "a local speech model was not downloaded");
            Err(Refusal::Detailed(detail))
        }
        Outcome::Failed(None, log) => Err(Refusal::Internal(log)),
    }
}

async fn download(speech: Arc<Speech>, call: Call) -> Answered {
    let (session, id) = named(&speech, call).await?;
    fetch(&speech, &id).await?;
    ok(&speech.local_models(&session).await)
}

/// Stops a download. What came of it stays, to go on from.
async fn cancel(speech: Arc<Speech>, call: Call) -> Answered {
    let (session, id) = named(&speech, call).await?;
    if let Some(transfer) = speech.synthesis.transfer()
        && transfer.model == id
    {
        transfer.stop().await;
    }
    ok(&speech.local_models(&session).await)
}

/// Removes a model, what only it reads of the files models share, and the
/// library once no installed model needs it.
async fn remove(speech: Arc<Speech>, call: Call) -> Answered {
    let (session, id) = named(&speech, call).await?;
    let files = speech.local.files(&id).ok_or_else(unknown)?;
    let claim = speech.synthesis.claim(|_| true);
    let _claim = claim.ok_or(Refusal::Invalid("speech_busy"))?;
    // After what it reads or times; a model that is loaded is let go, and no
    // other reading starts until all of this is gone.
    let quiet = speech.readers.unload(&id).await;
    let store = speech.store();
    speech
        .local
        .remove(&store, &id, &files)
        .map_err(Refusal::internal)?;
    if speech.local.speaks_through_espeak(&id) && !speech.local.any_espeak(&store) {
        // Where the library unpacks eSpeak's data.
        let cache = speech.options.get().state_dir.join("speech/cache");
        match std::fs::remove_dir_all(cache) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(Refusal::internal(error));
            }
            _ => {}
        }
    }
    if let Some(runtime) = speech.runtime()
        && !speech.local.any_installed(&store)
    {
        runtime.engine.remove().map_err(Refusal::internal)?;
    }
    drop(quiet);
    ok(&speech.local_models(&session).await)
}

/// Uses model files already on this machine, from a file or a folder to
/// search.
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
    // The request names a path on this machine and the answer tells what is
    // there.
    require(&session, Scope::FilesystemRead)?;
    let unavailable = || Refusal::Invalid("speech_unavailable");
    let runtime = speech.runtime().ok_or_else(unavailable)?;
    let claim = speech.synthesis.claim(|_| true);
    let claim = claim.ok_or(Refusal::Invalid("speech_busy"))?;
    let store = speech.store();
    let files = speech.local.all_files();
    let linked = store.link(files.clone(), request.path, false).await;
    let linked = linked.map_err(Refusal::internal)?;
    let linked = linked.iter().filter_map(|&index| files.get(index));
    let linked = linked.map(|file| file.filename.clone()).collect::<Vec<_>>();
    drop(claim);
    let model = speech.local.owner(&linked).ok_or_else(unknown)?;
    let files = speech.local.files(&model).ok_or_else(unknown)?;
    if !runtime.ready() || !files.iter().all(|file| store.is_ready(file)) {
        // The model file is in place; an install fetches only the library and
        // the voices it lacks.
        fetch(&speech, &model).await?;
    }
    // Upstream's answer to a link does not offer the word timing model.
    let mut catalog = speech.local_models(&session).await;
    if let Some(catalog) = catalog.as_object_mut() {
        catalog.shift_remove("wordTimingModel");
    }
    ok(&catalog)
}

/// The words of formulas, for clients that cannot say them themselves (the web
/// app can).
async fn math(speech: Arc<Speech>, call: Call) -> Answered {
    #[derive(Deserialize, Serialize)]
    struct Formula {
        tex: String,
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
    let words = speech.formula_words(&request.formulas, &request.language);
    let words = words.await;
    ok(&json!({
        "words": words.unwrap_or_else(|| vec![(); formulas.len()].into()),
    }))
}

impl Speech {
    async fn formula_words<F: Serialize>(&self, formulas: &[F], language: &str) -> Option<Value> {
        if formulas.is_empty() {
            return None;
        }
        let env = self.env.get();
        let packages = install::math();
        let state = &self.options.get().state_dir;
        let place = math::Place {
            node: self.node_program().await.ok()?,
            host: state.join("speech").join("host"),
            packages: Engine::new(
                state,
                install::named("math", &packages),
                packages,
                Arc::clone(&env.uuids),
            ),
            fetches: self.downloads(),
            fetcher: Arc::clone(&self.fetcher),
            clock: Arc::clone(&env.clock),
        };
        let formulas = serde_json::to_value(formulas).ok()?;
        self.formulas.speak(&place, &formulas, language).await
    }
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
    write(
        "/api/voice/synthesis/local/models/link",
        route(speech, post, link),
    );
}
