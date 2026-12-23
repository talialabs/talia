//! The routes of dictation on this machine: its state, its models, its settings
//! and a recording to write down.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::Method;
use axum::http::request::Parts;
use axum::response::IntoResponse;
use axum::routing::MethodFilter;
use serde::Deserialize;
use serde_json::json;
use talia_app::{ClientSession, Registry};
use talia_contracts::{
    AuthEnvironmentScope as Scope, ServerSettings, SpeechAcceleration, SpeechModelUnloadTimeout,
};
use talia_prims::{clock, js};

use super::{Answered, Call, Refusal, Speech, ok, require, route};
use crate::catalog::{self, Model};
use crate::dictation::Job;
use crate::engine::install::{self, Engine};
use crate::platform;
use crate::post_process::{self, Failure, Request};
use crate::recognizer::{self, Discovery, Recording, Setup};
use crate::slot::Outcome;
use crate::status::{self, Looked};
use crate::store::Store;
use crate::upload::{self, Encoding};

/// Room for the two texts of a clean-up, however they are escaped.
const CLEANUP_LIMIT: usize = 2 << 20;
/// How long a load ahead of a recording may take.
const PREPARE_WAIT: Duration = Duration::from_secs(120);
/// How long a recording waits for the model that finds silence, and how long
/// until it is asked for again after a failure.
const SILENCE_WAIT: Duration = Duration::from_secs(15);
const SILENCE_AGAIN_MILLIS: i64 = 10 * 60_000;

impl Speech {
    /// The settings, which also say how a loaded model is kept.
    pub(crate) fn current(&self) -> Arc<ServerSettings> {
        let settings = self.settings.get().current();
        let acceleration = named_choice(&settings.speech_acceleration);
        let model = self.catalog.selected(&settings.speech_model_id);
        self.recognizer.follow(
            model.map_or(settings.speech_model_id.as_str(), |model| &model.id),
            &acceleration,
            settings.speech_model_unload_timeout,
            &self.env.get().clock,
        );
        settings
    }

    /// Where the model that finds silence is. One that is not installed is
    /// asked for, and after a failure not again for a while.
    pub(crate) async fn silence(&self) -> Option<PathBuf> {
        let (store, model) = (self.store(), catalog::silero());
        // A model's download fetches it already.
        if self.dictation.transfer().is_some() {
            return store.installed_path(&model).await;
        }
        let clock = Arc::clone(&self.env.get().clock);
        if clock.now_millis() < self.silence_retry.load(Ordering::Relaxed) {
            return store.installed_path(&model).await;
        }
        let ignored = Arc::default();
        let fetched = store.download(&model, &self.fetcher, &ignored);
        if let Some(Ok(path)) = clock::timeout(clock.as_ref(), SILENCE_WAIT, fetched).await {
            return Some(path);
        }
        let again = clock.now_millis() + SILENCE_AGAIN_MILLIS;
        self.silence_retry.store(again, Ordering::Relaxed);
        tracing::warn!("the model that finds silence is missing; the recording is taken as is");
        None
    }

    /// What `model` is loaded from, when it and the engine are installed.
    pub(crate) async fn setup(
        &self,
        settings: &ServerSettings,
        model: &Model,
    ) -> Result<Setup, Refusal> {
        let store = self.store();
        let missing = || Refusal::Invalid("invalid_command");
        let path = store.installed_path(&model.file()).await;
        let path = path.ok_or_else(missing)?;
        if self.engine_missing() {
            return Err(missing());
        }
        let none = || Refusal::Internal("no speech engine is installed here".to_owned());
        let (module_url, library) = self.engine_entry().ok_or_else(none)?;
        let node = self.node_program().await;
        let node = node.map_err(|_| Refusal::Invalid("speech_unavailable"))?;
        let supported = platform::unsupported_reason().is_none();
        Ok(Setup {
            tidier: self.tidier(node.clone()).filter(|_| supported),
            node,
            host: self.options.get().state_dir.join("speech").join("host"),
            module_url,
            library,
            model: model.id.clone(),
            path,
            vad: store.installed_path(&catalog::silero()).await,
            acceleration: named_choice(&settings.speech_acceleration),
        })
    }

    /// What the status and the list of models are made of.
    fn looked<'a>(&'a self, settings: &'a ServerSettings, store: &'a Store) -> Looked<'a> {
        Looked {
            settings,
            catalog: &self.catalog,
            store,
            dictation: &self.dictation,
            recognizer: &self.recognizer,
            engine: self.engine().map_or(0, |engine| engine.missing()),
        }
    }

    /// Whether there is an engine to install before a model can run.
    fn engine_missing(&self) -> bool {
        self.engine().is_some_and(|engine| !engine.installed())
    }

    /// Where the engine to ask for graphics devices is, once it is installed.
    async fn discovery(&self) -> Option<Discovery> {
        if self.engine_missing() {
            return None;
        }
        let (module_url, library) = self.engine_entry()?;
        Some(Discovery {
            node: self.node_program().await.ok()?,
            host: self.options.get().state_dir.join("speech").join("host"),
            module_url,
            library,
        })
    }

    /// The binding's entry, as a `file:` URL, and the library it loads.
    fn engine_entry(&self) -> Option<(String, PathBuf)> {
        let root = self.engine_root()?;
        let packages = self.dictation_packages();
        let library = packages.as_deref().and_then(install::dictation_library)?;
        let entry = root.join("node_modules/transcribe-cpp/dist/index.js");
        let module_url = url::Url::from_file_path(entry).ok()?;
        Some((module_url.into(), root.join(library)))
    }

    async fn status(&self) -> Answered {
        let unsupported = self.unsupported_reason().await;
        let devices = match self.discovery().await.filter(|_| unsupported.is_none()) {
            Some(engine) => {
                let clock = &self.env.get().clock;
                self.recognizer.graphics_devices(&engine, clock).await
            }
            None => Vec::new(),
        };
        let (settings, store) = (self.current(), self.store());
        let looked = self.looked(&settings, &store);
        let status = status::status(&looked, unsupported, &devices);
        ok(&status.map_err(Refusal::internal)?)
    }

    fn models(&self, session: &ClientSession, benchmarks: bool) -> Answered {
        self.listed(session, benchmarks, None)
    }

    fn listed(
        &self,
        session: &ClientSession,
        benchmarks: bool,
        cancelled: Option<bool>,
    ) -> Answered {
        let (settings, store) = (self.settings.get().current(), self.store());
        let paths = session.has_scope(Scope::FilesystemRead.as_str());
        let looked = self.looked(&settings, &store);
        let mut models = status::models(&looked, benchmarks, paths);
        models.cancelled = cancelled;
        ok(&models)
    }

    /// The selected model and whether it is installed.
    fn chosen(&self) -> Option<(Model, bool)> {
        let settings = self.settings.get().current();
        let model = self.catalog.selected(&settings.speech_model_id)?;
        Some((model.clone(), self.store().is_ready(&model.file())))
    }

    fn known(&self, id: &str) -> Result<&Model, Refusal> {
        let model = self.catalog.get(id);
        model.ok_or(Refusal::Invalid("invalid_command"))
    }

    async fn require_supported(&self) -> Result<(), Refusal> {
        match self.unsupported_reason().await {
            Some(_) => Err(Refusal::Invalid("speech_unavailable")),
            None => Ok(()),
        }
    }

    /// The session of a request that changes speech: it may write settings.
    async fn writer(&self, parts: &Parts) -> Result<ClientSession, Refusal> {
        let session = self.session(parts).await?;
        require(&session, Scope::SettingsWrite)?;
        Ok(session)
    }
}

fn busy() -> Refusal {
    Refusal::Invalid("speech_busy")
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

async fn get_status(speech: Arc<Speech>, call: Call) -> Answered {
    speech.operator(&call.parts).await?;
    speech.status().await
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
    let claim = speech.dictation.claim(|downloading| downloading == id);
    let _claim = claim.ok_or_else(busy)?;
    let model = speech.known(&id)?;
    if !speech.store().is_ready(&model.file()) || speech.engine_missing() {
        return Err(Refusal::Invalid("invalid_command"));
    }
    drop(speech.recognizer.unload(None).await);
    speech.patch(json!({ "speechModelId": model.id })).await?;
    speech.models(&session, false)
}

/// Stops the download of a model. What came of it stays, to go on from.
async fn cancel(speech: Arc<Speech>, call: Call) -> Answered {
    let (session, id) = named(&speech, call).await?;
    if let Some(transfer) = speech.dictation.transfer()
        && transfer.model == id
    {
        transfer.stop().await;
    }
    speech.models(&session, false)
}

/// Removes an installed model; when it was the selected one, another that is
/// installed takes its place.
async fn remove(speech: Arc<Speech>, call: Call) -> Answered {
    let (session, id) = named(&speech, call).await?;
    let _claim = speech.dictation.claim(|_| true).ok_or_else(busy)?;
    let model = speech.known(&id)?;
    let store = speech.store();
    let was_selected = speech.chosen().is_some_and(|(used, _)| used.id == model.id);
    let quiet = speech.recognizer.unload(Some(&model.id)).await;
    store.remove(&model.file()).map_err(Refusal::internal)?;
    drop(quiet);
    let next = || {
        let mut others = speech.catalog.models().iter().filter(|m| m.id != model.id);
        others.find(|next| store.is_ready(&next.file()))
    };
    if was_selected && let Some(next) = next() {
        speech.patch(json!({ "speechModelId": next.id })).await?;
    }
    speech.models(&session, false)
}

/// Downloads a model, and the engine with the first one.
async fn download(speech: Arc<Speech>, call: Call) -> Answered {
    let (session, id) = named(&speech, call).await?;
    speech.require_supported().await?;
    let model = speech.known(&id)?;
    let job = Job {
        store: speech.store(),
        model: model.file(),
        silence: catalog::silero(),
        engine: speech.engine(),
        installer: Arc::clone(&speech.installer),
        fetcher: Arc::clone(&speech.fetcher),
        clock: Arc::clone(&speech.env.get().clock),
    };
    let size = job.engine.as_ref().map_or(0, Engine::missing);
    let started = speech
        .dictation
        .download(&id, size, |transfer| job.run(transfer));
    let transfer = started.ok_or_else(busy)?;
    match transfer.outcome().await {
        Outcome::Installed => speech.listed(&session, false, Some(false)),
        Outcome::Cancelled => speech.listed(&session, false, Some(true)),
        Outcome::Failed(Some(detail), log) => {
            tracing::error!(error = %log, "a speech model was not downloaded");
            Err(Refusal::Detailed(detail))
        }
        Outcome::Failed(None, log) => Err(Refusal::Internal(log)),
    }
}

/// Installs the models found at a path on this machine, as links.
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
    speech.require_supported().await?;
    let claim = speech.dictation.claim(|_| true).ok_or_else(busy)?;
    let store = speech.store();
    let models = speech.catalog.models();
    let files = models.iter().map(Model::file).collect();
    // Without the engine, a model that is linked already is named again, so
    // that linking it again installs the engine.
    let again = speech.engine_missing();
    let linked = store.link(files, request.path, again).await;
    let linked = linked.map_err(Refusal::internal)?;
    let first = linked.first().and_then(|&index| models.get(index));
    let first = first.ok_or(Refusal::Invalid("invalid_command"))?;
    if !speech.chosen().is_some_and(|(_, ready)| ready) {
        speech.patch(json!({ "speechModelId": first.id })).await?;
    }
    // A linked model needs the engine as a downloaded one does.
    if let Some(engine) = speech.engine() {
        let progress = Arc::default();
        let installed = speech
            .installer
            .install(&engine, &speech.fetcher, &progress);
        if let Err(error) = installed.await {
            let failed = match error.engine_detail() {
                Some(detail) => Refusal::Detailed(detail),
                None => Refusal::internal(error),
            };
            return Err(failed);
        }
    }
    drop(claim);
    speech.models(&session, false)
}

/// Loads the selected model ahead of a recording. A client that leaves does
/// not stop the load, which a recording may be waiting on.
async fn prepare(speech: Arc<Speech>, call: Call) -> Answered {
    speech.operator(&call.parts).await?;
    if speech.dictation.busy() {
        return Err(busy());
    }
    let settings = speech.current();
    speech.require_supported().await?;
    let missing = || Refusal::Invalid("invalid_command");
    let model = speech.catalog.selected(&settings.speech_model_id);
    let model = model.ok_or_else(missing)?;
    let downloading = speech.dictation.transfer();
    if downloading.is_some_and(|download| download.model == model.id) {
        return Ok(().into_response());
    }
    let setup = speech.setup(&settings, model).await?;
    let clock = Arc::clone(&speech.env.get().clock);
    let recognizer = Arc::clone(&speech.recognizer);
    let load = tokio::spawn(async move {
        let load = recognizer.prepare(&setup, Arc::clone(&clock));
        clock::timeout(clock.as_ref(), PREPARE_WAIT, load).await
    });
    match load.await.map_err(Refusal::internal)? {
        Some(loaded) => loaded.map_err(Refusal::internal)?,
        None => {
            return Err(Refusal::Internal(
                "the speech model did not load".to_owned(),
            ));
        }
    }
    Ok(().into_response())
}

async fn unload(speech: Arc<Speech>, call: Call) -> Answered {
    speech.writer(&call.parts).await?;
    // A download does not stand in the way of letting a model go.
    let _claim = speech.dictation.claim(|_| false).ok_or_else(busy)?;
    speech.require_supported().await?;
    drop(speech.recognizer.unload(None).await);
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
    speech.status().await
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
    speech.status().await
}

/// Writes a recording down with the selected model.
async fn transcribe(speech: Arc<Speech>, call: Call) -> Answered {
    speech.operator(&call.parts).await?;
    let body = call.recording().await?;
    let unreadable = || Refusal::Invalid("invalid_audio");
    let upload = upload::decode(&body).ok_or_else(unreadable)?;
    let settings = speech.current();
    let missing = || Refusal::Invalid("invalid_command");
    let model = speech.catalog.selected(&settings.speech_model_id);
    let model = model.ok_or_else(missing)?;
    let claim = speech
        .dictation
        .claim(|downloading| downloading == model.id);
    let _claim = claim.ok_or_else(busy)?;
    speech.require_supported().await?;
    let setup = speech.setup(&settings, model).await?;
    let decoded;
    let (audio, encoding) = if upload.encoding == Encoding::M4a {
        let clock = Arc::clone(&speech.env.get().clock);
        let made = speech.decoder.decode(upload.audio, clock.as_ref()).await;
        decoded = made.ok_or_else(unreadable)?;
        (&decoded[..], Encoding::Pcm16)
    } else {
        (upload.audio, upload.encoding)
    };
    let samples = samples(audio, encoding).ok_or_else(unreadable)?;
    let options = &upload.options;
    let language = effective(model, &options.speech_language);
    let translate =
        options.speech_translate_to_english && model.supports_translation && language != "en";

    let _transcribing = speech.recognizer.transcribing();
    let clock = Arc::clone(&speech.env.get().clock);
    let held = speech.recognizer.acquire(&setup, clock).await;
    let mut held = held.map_err(Refusal::internal)?;
    let long_form = held.loaded().is_some_and(|loaded| loaded.can.long_form);
    let vad = if options.speech_silence_filtering || !long_form {
        speech.silence().await
    } else {
        None
    };
    let recording = Recording {
        samples: &samples,
        options,
        language,
        translate,
        vad: vad.as_deref(),
    };
    let text = recognizer::transcribe(&mut held, &setup, &recording).await;
    ok(&json!({ "text": text.map_err(Refusal::internal)? }))
}

/// The recording as 32-bit floats, if it is what its encoding says
/// (`decodeSpeechPcm`). M4A is decoded before (`m4a.rs`).
pub(crate) fn samples(audio: &[u8], encoding: Encoding) -> Option<Cow<'_, [u8]>> {
    match encoding {
        Encoding::Float32 => {
            let (floats, rest) = audio.as_chunks::<4>();
            let loud = |bytes: &[u8; 4]| {
                let sample = f32::from_le_bytes(*bytes);
                sample.is_finite() && (-1.0..=1.0).contains(&sample)
            };
            let right = !floats.is_empty() && rest.is_empty() && floats.iter().all(loud);
            right.then_some(Cow::Borrowed(audio))
        }
        Encoding::Pcm16 => {
            let (shorts, rest) = audio.as_chunks::<2>();
            let right = !shorts.is_empty() && rest.is_empty();
            let float = |bytes: &[u8; 2]| f32::from(i16::from_le_bytes(*bytes)) / 32768.0;
            let floats = || shorts.iter().flat_map(|s| float(s).to_le_bytes()).collect();
            right.then(|| Cow::Owned(floats()))
        }
        Encoding::M4a => None,
    }
}

/// The language `model` is asked for when the person wants `intent`
/// (`effectiveSpeechLanguage`).
pub(crate) fn effective(model: &Model, intent: &str) -> String {
    let speaks = |language: &str| model.languages.iter().any(|one| one == language);
    let chosen = match model.languages.as_slice() {
        [only] => only.as_str(),
        _ if intent != "auto" && speaks(intent) => intent,
        _ if model.supports_language_detection => "auto",
        _ if speaks("en") => "en",
        [first, ..] => first.as_str(),
        [] => "auto",
    };
    chosen.to_owned()
}

/// `auto`, `cpu`, or the graphics device's name.
fn named_choice(acceleration: &SpeechAcceleration) -> String {
    match acceleration {
        SpeechAcceleration::Auto(_) => "auto".to_owned(),
        SpeechAcceleration::Cpu(_) => "cpu".to_owned(),
        SpeechAcceleration::String(device) => device.clone(),
    }
}

/// A dictation for a model to clean up.
async fn post_process(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let body = call.bytes(CLEANUP_LIMIT).await;
    let request = body.and_then(|body| talia_json::from_slice::<Request>(&body).ok());
    let request = request.filter(Request::valid).ok_or(Refusal::Undecodable)?;
    require(&session, Scope::OrchestrationOperate)?;
    let cleanup = speech.cleanup.get().map(|cleanup| &**cleanup);
    let cleaned = post_process::clean(cleanup, request).await;
    let text = cleaned.map_err(|failure| match failure {
        Failure::Model(detail) => Refusal::Detailed(detail),
        Failure::Here(error) => Refusal::Internal(error),
    })?;
    ok(&json!({ "text": text }))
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
    write("/api/voice/models/download", route(speech, post, download));
    write("/api/voice/models/link", route(speech, post, link));
    write("/api/voice/models/prepare", route(speech, post, prepare));
    write("/api/voice/models/unload", route(speech, post, unload));
    write("/api/voice/acceleration", route(speech, post, acceleration));
    write(
        "/api/voice/model-unload-timeout",
        route(speech, post, unload_timeout),
    );
    write("/api/voice/transcribe", route(speech, post, transcribe));
    write("/api/voice/post-process", route(speech, post, post_process));
}
