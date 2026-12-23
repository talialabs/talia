//! The model that listens (`native.ts`, and what `SpeechService.ts` does with
//! it): loaded into its own process on first use and kept there until it has
//! idled for the time the person set.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts::SpeechModelUnloadTimeout as Timeout;
use talia_prims::{Clock, js};
use tokio::sync::OwnedMutexGuard;
use tokio_util::sync::CancellationToken;

use crate::cleanup::{self, Heard, Tagger};
use crate::engine::child::{self, Child, ChildError, Samples};
use crate::text;
use crate::upload::Options;

/// How long a model that was loaded ahead of a recording waits for it when it
/// would otherwise be let go at once.
const PREPARED_IDLE: Duration = Duration::from_secs(5 * 60);
/// How long until a model that is in use is asked for again.
const IN_USE: Duration = Duration::from_secs(1);
const SCRIPT: &str = "upstream-dictation.mjs";
/// How long the engine may take to say which graphics devices it sees, and
/// after how long a failure it is asked again.
const DISCOVERY: Duration = Duration::from_secs(10);
const DISCOVERY_AGAIN_MILLIS: i64 = 60_000;

/// What a model is loaded from.
pub(crate) struct Setup {
    pub node: OsString,
    /// Where the host's files are written.
    pub host: PathBuf,
    /// The entry of the binding, as a `file:` URL.
    pub module_url: String,
    /// The library the binding loads: with this it looks for no other.
    pub library: PathBuf,
    pub model: String,
    pub path: PathBuf,
    /// The model that finds silence, where it is installed.
    pub vad: Option<PathBuf>,
    /// `auto`, `cpu`, or `gpu:` and a device.
    pub acceleration: String,
    /// The model that tidies English dictation, where this machine can run it.
    pub tidier: Option<cleanup::Place>,
}

/// What the loaded model says it can do.
#[derive(Debug, Default)]
pub(crate) struct Abilities {
    pub backend: String,
    pub languages: Vec<String>,
    pub streaming: bool,
    pub long_form: bool,
    pub translation: bool,
    pub vocabulary: bool,
}

/// The model nobody can use or load while this is kept.
pub(crate) type Quiet = OwnedMutexGuard<Option<Loaded>>;

pub(crate) struct Loaded {
    child: Child,
    model: String,
    /// What was asked for, not what it came to.
    acceleration: String,
    pub can: Abilities,
    closing: CancellationToken,
}

impl Loaded {
    /// Whether an exchange with it was left half done.
    fn broken(&self) -> bool {
        self.child.broken()
    }

    pub(crate) async fn request(
        &mut self,
        message: Value,
        samples: Option<Samples<'_>>,
    ) -> Result<Value, ChildError> {
        tokio::select! {
            () = self.closing.cancelled() => Err(ending()),
            reply = self.child.request(message, samples) => reply,
        }
    }

    /// A request whose answer is a text.
    pub(crate) async fn text(
        &mut self,
        message: Value,
        samples: Option<Samples<'_>>,
    ) -> Result<String, ChildError> {
        let mut reply = self.request(message, samples).await?;
        match reply.get_mut("text").map(Value::take) {
            Some(Value::String(text)) => Ok(text),
            _ => Err(ChildError::Said(
                "Invalid speech process response.".to_owned(),
            )),
        }
    }
}

fn ending() -> ChildError {
    ChildError::Stopped("the server is ending".to_owned())
}

#[derive(Default)]
struct State {
    loaded: bool,
    loading: usize,
    transcribing: usize,
    timeout: Option<Timeout>,
    timer: Option<CancellationToken>,
    /// The model whose `auto` did not work on a graphics device.
    cpu_only: Option<String>,
    /// The model last loaded under `auto` that came to the CPU.
    auto_on_cpu: Option<String>,
}

#[derive(Default)]
pub(crate) struct Recognizer {
    /// Held while a model loads and while it is used, so it does one thing at
    /// a time.
    held: Arc<tokio::sync::Mutex<Option<Loaded>>>,
    state: Mutex<State>,
    /// The graphics devices, once asked.
    devices: tokio::sync::Mutex<Option<Devices>>,
    closing: CancellationToken,
    /// Loaded beside the model, and let go with it.
    pub tagger: Arc<Tagger>,
}

/// The model, for one caller. Dropping it starts the time until it is let go.
pub(crate) struct Held {
    guard: Option<OwnedMutexGuard<Option<Loaded>>>,
    recognizer: Arc<Recognizer>,
    clock: Arc<dyn Clock>,
    /// The least it then stays.
    at_least: Duration,
}

impl Held {
    /// Whether `auto`, on what is not the CPU already, may still be tried there.
    pub(crate) fn may_move_to_cpu(&mut self, setup: &Setup) -> bool {
        setup.acceleration == "auto"
            && self
                .loaded()
                .is_some_and(|loaded| !loaded.can.backend.eq_ignore_ascii_case("cpu"))
    }

    pub(crate) fn loaded(&mut self) -> Option<&mut Loaded> {
        self.guard.as_mut().and_then(|guard| guard.as_mut())
    }

    pub(crate) fn model(&mut self) -> Result<&mut Loaded, ChildError> {
        self.loaded()
            .ok_or_else(|| ChildError::Stopped("no model is loaded".to_owned()))
    }

    /// Ends the model's process: after a failure it is not trusted.
    pub(crate) fn discard(&mut self) {
        if let Some(guard) = &mut self.guard {
            **guard = None;
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // A caller that left in the middle of an answer left the process
        // unusable.
        if self.loaded().is_some_and(|loaded| loaded.broken()) {
            self.discard();
        }
        let loaded = self.loaded().is_some();
        self.guard = None;
        if !loaded {
            self.recognizer.tagger.release();
        }
        self.recognizer.state().loaded = loaded;
        self.recognizer.schedule(&self.clock, self.at_least);
    }
}

/// One more of something while this lives.
pub(crate) struct Counted {
    recognizer: Arc<Recognizer>,
    of: fn(&mut State) -> &mut usize,
}

impl Drop for Counted {
    fn drop(&mut self) {
        *(self.of)(&mut self.recognizer.state()) -= 1;
    }
}

fn after(timeout: Timeout) -> Option<Duration> {
    let minutes = match timeout {
        Timeout::Never => return None,
        Timeout::Immediately => 0,
        Timeout::Min2 => 2,
        Timeout::Min5 => 5,
        Timeout::Min10 => 10,
        Timeout::Min15 => 15,
        Timeout::Hour1 => 60,
    };
    Some(Duration::from_secs(minutes * 60))
}

impl Recognizer {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn count(self: &Arc<Self>, of: fn(&mut State) -> &mut usize) -> Counted {
        *of(&mut self.state()) += 1;
        Counted {
            recognizer: Arc::clone(self),
            of,
        }
    }

    pub(crate) fn transcribing(self: &Arc<Self>) -> Counted {
        self.count(|state| &mut state.transcribing)
    }

    pub(crate) fn is_transcribing(&self) -> bool {
        self.state().transcribing > 0
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.state().loading > 0
    }

    pub(crate) fn is_loaded(&self) -> bool {
        self.state().loaded
    }

    /// Whether `auto` comes to the CPU for `model`, whatever devices there are.
    pub(crate) fn auto_uses_cpu(&self, model: &str) -> bool {
        let state = self.state();
        state.cpu_only.as_deref() == Some(model)
            || state.loaded && state.auto_on_cpu.as_deref() == Some(model)
    }

    /// The graphics devices the engine sees (`discoverGpuDevices`): asked for
    /// once, and after a failure again a minute later. None when it cannot say.
    pub(crate) async fn graphics_devices(
        &self,
        engine: &Discovery,
        clock: &Arc<dyn Clock>,
    ) -> Vec<Value> {
        let mut devices = self.devices.lock().await;
        match &*devices {
            Some(Devices::Found(found)) => return found.clone(),
            Some(Devices::Failed(until)) if clock.now_millis() < *until => return Vec::new(),
            _ => {}
        }
        let asked = tokio::select! {
            () = self.closing.cancelled() => return Vec::new(),
            asked = talia_prims::clock::timeout(clock.as_ref(), DISCOVERY, engine.ask()) => asked,
        };
        let (kept, found) = match asked {
            Some(Ok(found)) => (Devices::Found(found.clone()), found),
            failed => {
                tracing::warn!(?failed, "the graphics devices could not be listed");
                let until = clock.now_millis() + DISCOVERY_AGAIN_MILLIS;
                (Devices::Failed(until), Vec::new())
            }
        };
        *devices = Some(kept);
        found
    }

    fn set_timeout(self: &Arc<Self>, timeout: Timeout, clock: &Arc<dyn Clock>) {
        let before = self.state().timeout.replace(timeout);
        if before.is_some_and(|before| before != timeout) {
            self.schedule(clock, Duration::ZERO);
        }
    }

    fn schedule(self: &Arc<Self>, clock: &Arc<dyn Clock>, at_least: Duration) {
        let mut state = self.state();
        if let Some(timer) = state.timer.take() {
            timer.cancel();
        }
        let timeout = state.timeout.unwrap_or(Timeout::Min15);
        let Some(delay) = after(timeout).filter(|_| state.loaded) else {
            return;
        };
        let timer = self.closing.child_token();
        state.timer = Some(timer.clone());
        drop(state);
        let (this, clock) = (Arc::clone(self), Arc::clone(clock));
        let mut wait = clock.sleep(delay.max(at_least));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = timer.cancelled() => return,
                    () = wait => {}
                }
                if let Ok(mut held) = this.held.try_lock() {
                    *held = None;
                    this.state().loaded = false;
                    this.tagger.release();
                    return;
                }
                wait = clock.sleep(IN_USE);
            }
        });
    }

    async fn hold(self: &Arc<Self>, clock: Arc<dyn Clock>) -> Result<Held, ChildError> {
        let guard = Arc::clone(&self.held).lock_owned().await;
        if self.closing.is_cancelled() {
            return Err(ending());
        }
        Ok(Held {
            guard: Some(guard),
            recognizer: Arc::clone(self),
            clock,
            at_least: Duration::ZERO,
        })
    }

    /// The model of `setup`, loaded if it is not. A load that another caller
    /// started is waited for, not done twice.
    pub(crate) async fn acquire(
        self: &Arc<Self>,
        setup: &Setup,
        clock: Arc<dyn Clock>,
    ) -> Result<Held, ChildError> {
        let mut held = self.hold(clock).await?;
        let cpu_only = self.state().cpu_only.as_deref() == Some(&setup.model);
        let acceleration = match setup.acceleration.as_str() {
            "auto" if cpu_only => "cpu",
            chosen => chosen,
        };
        let same = held.loaded().is_some_and(|loaded| {
            loaded.model == setup.model && loaded.acceleration == acceleration
        });
        if same {
            return Ok(held);
        }
        self.load(&mut held, setup, acceleration).await?;
        Ok(held)
    }

    /// As `acquire`, ahead of a recording: a model that would be let go at
    /// once waits for it a while.
    pub(crate) async fn prepare(
        self: &Arc<Self>,
        setup: &Setup,
        clock: Arc<dyn Clock>,
    ) -> Result<(), ChildError> {
        let mut held = self.acquire(setup, clock).await?;
        if self.state().timeout == Some(Timeout::Immediately) {
            held.at_least = PREPARED_IDLE;
        }
        Ok(())
    }

    /// What a request's settings say about keeping a model and placing it.
    pub(crate) fn follow(
        self: &Arc<Self>,
        model: &str,
        acceleration: &str,
        timeout: Timeout,
        clock: &Arc<dyn Clock>,
    ) {
        let mut state = self.state();
        if state.cpu_only.as_deref() != Some(model) || acceleration != "auto" {
            state.cpu_only = None;
        }
        drop(state);
        self.set_timeout(timeout, clock);
    }

    /// Lets the model go, after whatever uses it; with `only`, when it is
    /// that one. Keep what is returned until its file is gone: who waits would
    /// load it again.
    pub(crate) async fn unload(self: &Arc<Self>, only: Option<&str>) -> Quiet {
        let mut held = Arc::clone(&self.held).lock_owned().await;
        let other = |only| held.as_ref().is_some_and(|loaded| loaded.model != only);
        if only.is_some_and(other) {
            return held;
        }
        *held = None;
        self.tagger.release();
        let mut state = self.state();
        state.loaded = false;
        if let Some(timer) = state.timer.take() {
            timer.cancel();
        }
        drop(state);
        held
    }

    /// The server is ending: what runs is given up and nothing more is loaded.
    pub(crate) async fn close(self: &Arc<Self>) {
        self.closing.cancel();
        drop(self.unload(None).await);
        self.tagger.close().await;
    }

    async fn load(
        self: &Arc<Self>,
        held: &mut Held,
        setup: &Setup,
        acceleration: &str,
    ) -> Result<(), ChildError> {
        held.discard();
        self.state().loaded = false;
        let _loading = self.count(|state| &mut state.loading);
        let mut loaded = self.start(setup, acceleration).await;
        // A graphics device the engine cannot use: the CPU does instead.
        if let Err(error) = &loaded
            && acceleration == "auto"
            && !self.closing.is_cancelled()
        {
            tracing::warn!(%error, "the speech model did not load; trying on the CPU");
            loaded = self.start(setup, "cpu").await;
        }
        let mut loaded = loaded?;
        acceleration.clone_into(&mut loaded.acceleration);
        let on_cpu = acceleration == "auto" && loaded.can.backend.eq_ignore_ascii_case("cpu");
        let auto_on_cpu = on_cpu.then(|| setup.model.clone());
        if let Some(guard) = &mut held.guard {
            **guard = Some(loaded);
        }
        let mut state = self.state();
        state.loaded = true;
        state.auto_on_cpu = auto_on_cpu;
        Ok(())
    }

    async fn start(&self, setup: &Setup, acceleration: &str) -> Result<Loaded, ChildError> {
        let stopped = |error: std::io::Error| ChildError::Stopped(error.to_string());
        child::put_host(&setup.host).map_err(stopped)?;
        // Registering a backend can start its driver even for a model on the
        // CPU.
        let mut variables = vec![("TRANSCRIBE_LIBRARY", setup.library.as_os_str())];
        if acceleration == "cpu" {
            variables.push(("TRANSCRIBE_BACKENDS", "cpu".as_ref()));
        }
        let child = Child::start(&setup.node, &setup.host, SCRIPT, &variables).map_err(stopped)?;
        let mut loaded = Loaded {
            child,
            model: setup.model.clone(),
            acceleration: acceleration.to_owned(),
            can: Abilities::default(),
            closing: self.closing.clone(),
        };
        // The library's default is a thread per core, and those threads spin
        // while they wait for one another.
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        let load = json!({
            "kind": "load",
            "path": setup.path,
            "moduleUrl": setup.module_url,
            "acceleration": acceleration,
            "vadPath": setup.vad,
            "nThreads": cores.min((cores / 2).max(2)),
        });
        let reply = loaded.request(load, None).await?;
        let says = |name: &str| reply.get(name).and_then(Value::as_bool) == Some(true);
        loaded.can = Abilities {
            backend: reply
                .get("backend")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            languages: reply
                .get("languages")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            streaming: says("supportsStreaming"),
            long_form: says("supportsLongForm"),
            translation: says("supportsTranslation"),
            vocabulary: says("supportsVocabulary"),
        };
        Ok(loaded)
    }
}

/// The engine, as far as asking it what it sees takes.
pub(crate) struct Discovery {
    pub node: OsString,
    pub host: PathBuf,
    pub module_url: String,
    pub library: PathBuf,
}

/// What the engine said it sees, or until when it is not asked again.
enum Devices {
    Found(Vec<Value>),
    Failed(i64),
}

impl Discovery {
    /// In a process of its own, which starts the graphics drivers and ends.
    async fn ask(&self) -> Result<Vec<Value>, ChildError> {
        let stopped = |error: std::io::Error| ChildError::Stopped(error.to_string());
        child::put_host(&self.host).map_err(stopped)?;
        let variables = [("TRANSCRIBE_LIBRARY", self.library.as_os_str())];
        let mut child =
            Child::start(&self.node, &self.host, SCRIPT, &variables).map_err(stopped)?;
        let message = json!({ "kind": "devices", "moduleUrl": self.module_url });
        let mut reply = child.request(message, None).await?;
        match reply.get_mut("devices").map(Value::take) {
            Some(Value::Array(devices)) => Ok(devices),
            _ => Err(ChildError::Said("no list of devices".to_owned())),
        }
    }
}

/// A recording to write down.
pub(crate) struct Recording<'a> {
    /// 16 kHz mono, 32-bit floats, little endian.
    pub samples: &'a [u8],
    pub options: &'a Options,
    /// The language the model is asked for, or `auto`.
    pub language: String,
    pub translate: bool,
    pub vad: Option<&'a Path>,
}

/// Writes a recording down with the model `held`. A graphics device that
/// fails at it under `auto` is given up for the CPU once.
pub(crate) async fn transcribe(
    held: &mut Held,
    setup: &Setup,
    recording: &Recording<'_>,
) -> Result<String, ChildError> {
    let result = write_down(held, setup, recording).await;
    if result.is_err() {
        held.discard();
    }
    result
}

async fn write_down(
    held: &mut Held,
    setup: &Setup,
    recording: &Recording<'_>,
) -> Result<String, ChildError> {
    let options = recording.options;
    let terms = terms(held.model()?, options).await?;
    let hints = options.speech_hints.as_deref().unwrap_or_default();
    let words = terms.iter().map(String::as_str);
    let words = text::recognition_words(hints, words, |_| true);

    let first = run(held.model()?, recording, &words).await;
    let (heard, with_vocabulary) = match first {
        Ok(heard) => heard,
        Err(error) => {
            if !held.may_move_to_cpu(setup) {
                return Err(error);
            }
            tracing::warn!(%error, "dictation failed; trying on the CPU");
            on_the_cpu(held, setup).await?;
            run(held.model()?, recording, &words).await?
        }
    };

    let correct = json!({
        "kind": "correct",
        "text": heard,
        // A model that was told the words needs no guessing at them.
        "words": !with_vocabulary,
        "dictionary": options.speech_custom_words,
    });
    let heard = held.model()?.text(correct, None).await?;
    let spoken = Spoken {
        options,
        language: &recording.language,
        translate: recording.translate,
        terms: &terms,
    };
    Ok(finish(held, setup, &spoken, heard).await)
}

/// What a text that was heard is finished with.
pub(crate) struct Spoken<'a> {
    pub options: &'a Options,
    /// The language the model was asked for, or `auto`.
    pub language: &'a str,
    pub translate: bool,
    /// The dictionary's terms.
    pub terms: &'a [String],
}

/// English goes through the model that tidies it when that is installed and
/// answers in time; anything else loses its filler words by the list.
pub(crate) async fn finish(
    held: &Held,
    setup: &Setup,
    spoken: &Spoken<'_>,
    heard: String,
) -> String {
    let options = spoken.options;
    let language = if spoken.translate {
        "en"
    } else {
        spoken.language
    };
    let english = language
        .split(['-', '_'])
        .next()
        .is_some_and(|base| base.eq_ignore_ascii_case("en"));
    if options.speech_remove_filler_words
        && english
        && let Some(place) = &setup.tidier
    {
        let cue = options.speech_correction_word.as_deref();
        let cue = js::trim(cue.unwrap_or_default());
        let hints = options.speech_hints.as_deref().unwrap_or_default();
        let terms = hints.iter().chain(spoken.terms).cloned();
        let tidied = Heard {
            text: heard.clone(),
            asr: if setup.model.to_ascii_lowercase().contains("parakeet") {
                "parakeet"
            } else {
                "qwen3"
            },
            terms: terms.chain([cue.to_owned()]).collect(),
        };
        let tagger = &held.recognizer.tagger;
        let tidied = tagger.clean(place.clone(), tidied).await;
        // The correction cue is kept for the separately consented cleanup pass.
        if let Some(tidied) = tidied
            && text::count_cue(&tidied, cue) == text::count_cue(&heard, cue)
        {
            return js::trim(&tidied).to_owned();
        }
    }
    tidy(heard, options, spoken.language, spoken.translate)
}

/// The text without filler words, if the person wants that, and without space
/// around it.
fn tidy(mut heard: String, options: &Options, language: &str, translate: bool) -> String {
    if options.speech_remove_filler_words {
        let language = if translate { "en" } else { language };
        let cue = options.speech_correction_word.as_deref();
        heard = text::remove_filler_words(&heard, language, cue);
    }
    js::trim(&heard).to_owned()
}

/// Loads the model of `setup` again on the CPU, where `auto` stays from then on.
pub(crate) async fn on_the_cpu(held: &mut Held, setup: &Setup) -> Result<(), ChildError> {
    let recognizer = Arc::clone(&held.recognizer);
    recognizer.load(held, setup, "cpu").await?;
    recognizer.state().cpu_only = Some(setup.model.clone());
    Ok(())
}

/// The dictionary's terms, as upstream tidies them.
pub(crate) async fn terms(
    loaded: &mut Loaded,
    options: &Options,
) -> Result<Vec<String>, ChildError> {
    let words = json!({ "kind": "words", "dictionary": options.speech_custom_words });
    let mut reply = loaded.request(words, None).await?;
    let terms = reply.get_mut("terms").map(Value::take);
    let terms = terms.and_then(|terms| serde_json::from_value(terms).ok());
    Ok(terms.unwrap_or_default())
}

/// The text, and whether the model was told the words.
pub(crate) async fn run(
    loaded: &mut Loaded,
    recording: &Recording<'_>,
    words: &[&str],
) -> Result<(String, bool), ChildError> {
    // Only plain transcription takes a vocabulary.
    let told = loaded.can.vocabulary && !recording.translate && !words.is_empty();
    let mut options = json!({ "timestamps": "none" });
    if let Some(language) = spelled(&loaded.can.languages, &recording.language) {
        options["language"] = language.into();
    }
    if recording.translate {
        options["task"] = "translate".into();
        options["targetLanguage"] = "en".into();
    }
    if told {
        options["vocabulary"] = words.into();
    }
    let message = json!({
        "kind": "transcribe",
        "options": options,
        "filterSilence": recording.options.speech_silence_filtering,
        "vadPath": recording.vad,
    });
    let samples = Samples {
        name: "pcm",
        kind: "f32",
        bytes: recording.samples,
    };
    let heard = loaded.text(message, Some(samples)).await?;
    Ok((heard, told))
}

/// The language in the loaded model's own spelling; a model takes no other
/// (`nativeSpeechLanguage`). `None` leaves it to the model.
pub(crate) fn spelled<'a>(advertised: &'a [String], language: &'a str) -> Option<&'a str> {
    if language == "auto" {
        return None;
    }
    let tag = |value: &str| value.to_lowercase().replace('_', "-");
    let wanted = tag(language);
    let found = advertised
        .iter()
        .find(|entry| *entry == language)
        .or_else(|| advertised.iter().find(|entry| tag(entry) == wanted))
        .or_else(|| {
            let base = |entry: &&String| tag(entry).split('-').next() == Some(wanted.as_str());
            (!wanted.contains('-')).then(|| advertised.iter().find(base))?
        });
    Some(found.map_or(language, String::as_str))
}
