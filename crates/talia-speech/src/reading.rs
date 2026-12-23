//! The models that read aloud, at work (`LocalSpeechSynthesis.ts`,
//! `localSynthesisWorker.ts`, `SpeechAligner.ts`): upstream's worker in a
//! process of its own for the model that speaks, and another for the model
//! that times words. Each holds one model, answers one caller at a time and is
//! ended when it has idled ten minutes. Upstream's own functions split a text
//! into sentences, spell its words and time them.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use hyper::body::Bytes;
use serde_json::{Value, json};
use talia_prims::Clock;
use tokio::sync::{OwnedMutexGuard, mpsc};
use tokio_util::sync::CancellationToken;

use crate::cloud::synthesize::{Part, Pcm, Reason, Request};
use crate::engine::child::{self, Child, ChildError, Samples};
use crate::http::Speech;
use crate::local::{Runtime, WORD_TIMING_MODEL_ID};
use crate::mp3;
use crate::streams::Timed;
use crate::words::Word;

/// `IDLE_UNLOAD_MS`.
const IDLE_UNLOAD: Duration = Duration::from_secs(10 * 60);
const SCRIPT: &str = "upstream-synthesis.mjs";
/// `ENCODE_SLICE_SAMPLES`: the audio goes on in pieces this long.
const SLICE: usize = 1152 * 20;
const UNAVAILABLE: Reason = "unavailable";
const MISSING: Reason = "missing-model";

/// A process and the model it has loaded.
pub(crate) struct Worker {
    child: Child,
    model: Option<String>,
    languages: Vec<String>,
}

#[derive(Default)]
struct Inner {
    held: Arc<tokio::sync::Mutex<Option<Worker>>>,
    turns: AtomicU64,
}

/// A process that is kept for the next caller.
#[derive(Clone, Default)]
struct Resident(Arc<Inner>);

/// The process, for one caller. Dropping it starts the time until it is ended.
struct Turn {
    held: OwnedMutexGuard<Option<Worker>>,
    resident: Resident,
    clock: Arc<dyn Clock>,
    closing: CancellationToken,
}

impl Resident {
    async fn turn(&self, clock: Arc<dyn Clock>, closing: &CancellationToken) -> Option<Turn> {
        let held = Arc::clone(&self.0.held).lock_owned().await;
        (!closing.is_cancelled()).then(|| Turn {
            held,
            resident: self.clone(),
            clock,
            closing: closing.clone(),
        })
    }

    /// Ends the process, after whoever uses it; with `only`, when it holds
    /// that model. Until what is returned is dropped, none is started.
    async fn end(&self, only: Option<&str>) -> Quiet {
        let mut held = Arc::clone(&self.0.held).lock_owned().await;
        let holds = |only| {
            held.as_ref()
                .is_some_and(|w| w.model.as_deref() == Some(only))
        };
        if only.is_none_or(holds) {
            *held = None;
        }
        held
    }
}

/// A [`Resident`] nobody can use while this is kept.
pub(crate) type Quiet = OwnedMutexGuard<Option<Worker>>;

impl Drop for Turn {
    fn drop(&mut self) {
        let turn = self.resident.0.turns.fetch_add(1, Ordering::SeqCst) + 1;
        // A question that was given up leaves a process that cannot answer:
        // it goes now, with what it holds.
        if self.held.as_mut().is_some_and(|w| !w.child.alive()) {
            *self.held = None;
        }
        if self.held.is_none() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let (resident, closing) = (self.resident.clone(), self.closing.clone());
        let wait = self.clock.sleep(IDLE_UNLOAD);
        tokio::spawn(async move {
            tokio::select! {
                () = closing.cancelled() => return,
                () = wait => {}
            }
            let mut held = resident.0.held.lock().await;
            if resident.0.turns.load(Ordering::SeqCst) == turn {
                *held = None;
            }
        });
    }
}

/// The two processes of reading aloud.
#[derive(Default)]
pub(crate) struct Readers {
    speaking: Resident,
    timing: Resident,
    closing: CancellationToken,
}

impl Readers {
    /// Lets the model `id` go, after what it does. Keep what is returned
    /// until its files are gone: a reading that waits would load them again.
    pub(crate) async fn unload(&self, id: &str) -> Quiet {
        if id == WORD_TIMING_MODEL_ID {
            self.timing.end(None).await
        } else {
            self.speaking.end(Some(id)).await
        }
    }

    /// The server is ending: what runs is given up and nothing more is loaded.
    pub(crate) async fn close(&self) {
        self.closing.cancel();
        drop(self.speaking.end(None).await);
        drop(self.timing.end(None).await);
    }
}

/// What a process is started from.
struct Ground {
    node: std::ffi::OsString,
    host: PathBuf,
    /// The library in the engine's folder, and `koffi` beside it: both are
    /// named by their path. [`Runtime::ready`] has seen that no file of the
    /// folder is missing, so `koffi` finds its binary there too.
    library: PathBuf,
    koffi: PathBuf,
    backend: &'static str,
}

impl Ground {
    async fn of(speech: &Speech, runtime: &Runtime) -> Result<Self, Reason> {
        let root = runtime.engine.root();
        let koffi = root.join("node_modules/koffi/package.json");
        if !runtime.ready() {
            return Err(MISSING);
        }
        let node = speech.node_program().await.map_err(|reason| {
            tracing::warn!(%reason, "no local model can read aloud");
            UNAVAILABLE
        })?;
        Ok(Self {
            node,
            host: speech.options.get().state_dir.join("speech").join("host"),
            library: root.join(runtime.library),
            koffi,
            backend: runtime.backend,
        })
    }

    fn start(&self, variables: &[(&str, &OsStr)]) -> Result<Worker, ChildError> {
        let stopped = |error: std::io::Error| ChildError::Stopped(error.to_string());
        child::put_host(&self.host).map_err(stopped)?;
        let child = Child::start(&self.node, &self.host, SCRIPT, variables).map_err(stopped)?;
        Ok(Worker {
            child,
            model: None,
            languages: Vec::new(),
        })
    }

    /// Asks `worker` to load the model at `path`.
    async fn load(
        &self,
        worker: &mut Worker,
        kind: &str,
        path: &PathBuf,
    ) -> Result<(), ChildError> {
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        let message = json!({
            "kind": kind,
            "libraryPath": self.library,
            "koffiPackage": self.koffi,
            "backend": self.backend,
            "modelPath": path,
            "threads": cores.saturating_sub(1).clamp(1, 8),
        });
        let reply = worker.child.request(message, None).await?;
        let languages = reply.get("languages").and_then(Value::as_array);
        let languages = languages.into_iter().flatten().filter_map(Value::as_str);
        worker.languages = languages.map(str::to_owned).collect();
        let backend = reply.get("backend").and_then(Value::as_str);
        tracing::info!(
            backend = backend.unwrap_or("unknown"),
            kind,
            "loaded a local speech model"
        );
        Ok(())
    }
}

/// `localSynthesisLanguage`: the language a model declares for a setting such
/// as `en-US`; `auto` picks none.
pub(crate) fn language<'a>(setting: &str, languages: &'a [String]) -> Option<&'a str> {
    let wanted = setting.to_lowercase();
    let base = wanted.split('-').next().unwrap_or_default();
    let lower = |language: &String| language.to_lowercase();
    languages
        .iter()
        .find(|language| lower(language) == wanted)
        .or_else(|| languages.iter().find(|language| lower(language) == base))
        .or_else(|| {
            let based = |l: &&String| lower(l).split('-').next() == Some(base);
            languages.iter().find(based)
        })
        .map(String::as_str)
}

/// The files of one reading, found on disk.
struct Voice {
    id: String,
    path: PathBuf,
    /// The variables its process gets: where eSpeak's data is.
    espeak: Option<(PathBuf, PathBuf)>,
    voice: Option<PathBuf>,
}

impl Speech {
    /// The verified model and eSpeak files of `id`, or nothing while any is
    /// missing (`loadablePaths`).
    async fn loadable(&self, id: &str, voice: &str) -> Result<Voice, Reason> {
        let definition = self.local.definition(id).ok_or("model-unavailable")?;
        let store = self.store();
        let path = store
            .installed_path(&definition.file())
            .await
            .ok_or(MISSING)?;
        let espeak = match definition.espeak_data() {
            Some(data) => {
                let data = store.installed_path(&data).await.ok_or(MISSING)?;
                let cache = self.options.get().state_dir.join("speech").join("cache");
                Some((data, cache))
            }
            None => None,
        };
        let voice = match definition.voice(voice).file() {
            Some(file) => Some(store.installed_path(&file).await.ok_or(MISSING)?),
            None => None,
        };
        Ok(Voice {
            id: definition.id().to_owned(),
            path,
            espeak,
            voice,
        })
    }
}

/// The process of `turn` with the model of `voice` loaded.
async fn speaker<'a>(
    turn: &'a mut Turn,
    ground: &Ground,
    voice: &Voice,
) -> Result<&'a mut Worker, ChildError> {
    let kept = turn
        .held
        .as_mut()
        .is_some_and(|worker| worker.model.as_deref() == Some(&voice.id) && worker.child.alive());
    if !kept {
        *turn.held = None;
        let variables = voice.espeak.iter().flat_map(|(data, cache)| {
            [
                ("AUDIOCPP_ESPEAK_DATA", data.as_os_str()),
                ("AUDIOCPP_ESPEAK_CACHE", cache.as_os_str()),
            ]
        });
        let mut worker = ground.start(&variables.collect::<Vec<_>>())?;
        ground.load(&mut worker, "load", &voice.path).await?;
        worker.model = Some(voice.id.clone());
        *turn.held = Some(worker);
    }
    let none = || ChildError::Stopped("no model is loaded".to_owned());
    turn.held.as_mut().ok_or_else(none)
}

/// Loads an installed model ahead of playback (`prepare`).
pub(crate) async fn prepare(speech: Arc<Speech>, model: String) {
    let Some(runtime) = speech.runtime() else {
        return;
    };
    let Ok(voice) = speech.loadable(&model, "").await else {
        return;
    };
    let Ok(ground) = Ground::of(&speech, &runtime).await else {
        return;
    };
    let readers = &speech.readers;
    let clock = Arc::clone(&speech.env.get().clock);
    let Some(mut turn) = readers.speaking.turn(clock, &readers.closing).await else {
        return;
    };
    let loaded = tokio::select! {
        () = readers.closing.cancelled() => return,
        loaded = speaker(&mut turn, &ground, &voice) => loaded.map(|_| ()),
    };
    if let Err(error) = loaded {
        tracing::warn!(%error, "a local speech model failed to load");
    }
}

/// Reads `request`'s text with a model here and sends what comes of it to
/// `out`. The reading goes on in a task of its own, so that a reader who
/// leaves stops it after the line in progress and the model stays loaded.
pub(crate) async fn read(
    speech: Arc<Speech>,
    request: Request,
    out: mpsc::Sender<Part>,
) -> Result<(), Reason> {
    let reading = tokio::spawn(async move {
        let spoken = speak(&speech, &request, &out).await;
        if let Err(reason) = spoken {
            tracing::debug!(reason, "a local reading ended");
        }
        spoken
    });
    reading.await.unwrap_or(Err(UNAVAILABLE))
}

fn failed(error: &ChildError) -> Reason {
    tracing::warn!(%error, "local speech synthesis failed");
    UNAVAILABLE
}

async fn speak(speech: &Speech, request: &Request, out: &mpsc::Sender<Part>) -> Result<(), Reason> {
    let runtime = speech.runtime().ok_or(UNAVAILABLE)?;
    let definition = speech.local.definition(&request.model);
    let definition = definition.ok_or("model-unavailable")?;
    let voice = speech.loadable(&request.model, &request.voice).await?;
    let ground = Ground::of(speech, &runtime).await?;
    let readers = &speech.readers;
    let clock = Arc::clone(&speech.env.get().clock);
    // A request abandoned while it waits stops waiting.
    let turn = tokio::select! {
        turn = readers.speaking.turn(clock, &readers.closing) => turn,
        () = out.closed() => return Ok(()),
    };
    let mut turn = turn.ok_or(UNAVAILABLE)?;
    let spoken = tokio::select! {
        () = readers.closing.cancelled() => Err(UNAVAILABLE),
        spoken = say(&mut turn, &ground, &voice, definition, request, out) => spoken,
    };
    spoken
}

async fn say(
    turn: &mut Turn,
    ground: &Ground,
    voice: &Voice,
    definition: &crate::local::Definition,
    request: &Request,
    out: &mpsc::Sender<Part>,
) -> Result<(), Reason> {
    let worker = speaker(turn, ground, voice).await.map_err(|e| failed(&e))?;
    if out.is_closed() {
        return Ok(());
    }
    let lines = json!({
        "kind": "lines",
        "text": request.text,
        "speakable": definition.speakable(),
    });
    let lines = worker.child.request(lines, None).await;
    let mut lines = lines.map_err(|e| failed(&e))?;
    let mut spoken = json!({
        "lines": lines["lines"].take(),
        "options": definition.options(&request.voice, voice.voice.as_deref(), request.speed),
    });
    if definition.takes_language()
        && let Some(language) = language(&request.language, &worker.languages)
    {
        spoken["language"] = language.into();
    }
    if definition.voice(&request.voice).is_clip()
        && let Some(clip) = &voice.voice
    {
        spoken["voiceClip"] = json!(clip);
    }
    let message = json!({ "kind": "synthesize", "request": spoken });
    let (heard, mut parts) = mpsc::channel(4);
    let spoke = worker.child.converse(message, out.closed(), heard);
    let mut audio = Audio::default();
    let send = async {
        let mut bad = false;
        while let Some((message, bytes)) = parts.recv().await {
            if message["type"] == "t3-synthesis-pcm" && !bad {
                bad = audio.hear(&message, &bytes, out).await.is_err();
            }
        }
        bad
    };
    let (spoke, bad) = tokio::join!(spoke, send);
    spoke.map_err(|e| failed(&e))?;
    if bad {
        return Err(UNAVAILABLE);
    }
    if let Some(encoder) = audio.encoder.take()
        && !out.is_closed()
    {
        let rest = encoder.finish();
        if !rest.is_empty() {
            let _ = out.send(Part::Audio(rest.into())).await;
        }
    }
    Ok(())
}

/// One encoder spans the whole reply, so PCM time is MP3 time.
#[derive(Default)]
struct Audio {
    encoder: Option<mp3::Encoder>,
    seconds: f64,
}

impl Audio {
    /// A part of the audio and the line it speaks. A reader that has gone
    /// takes nothing more.
    async fn hear(
        &mut self,
        message: &Value,
        bytes: &[u8],
        out: &mpsc::Sender<Part>,
    ) -> Result<(), Reason> {
        let number = |value: &Value| value.as_u64().and_then(|n| usize::try_from(n).ok());
        let rate = message["rate"].as_u64().and_then(|n| u32::try_from(n).ok());
        let start = number(&message["span"]["start"]);
        let end = number(&message["span"]["end"]);
        let (Some(rate), Some(start), Some(end)) = (rate, start, end) else {
            return Err(UNAVAILABLE);
        };
        if !mp3::encodable(rate, 1) {
            tracing::warn!(rate, "a model speaks at a rate MP3 cannot carry");
            return Err(UNAVAILABLE);
        }
        let (samples, _) = bytes.as_chunks::<2>();
        let samples = samples.iter().map(|b| i16::from_le_bytes(*b));
        let samples = samples.collect::<Vec<_>>();
        let encoder = self.encoder.get_or_insert_with(|| mp3::Encoder::new(rate));
        let pcm = Pcm {
            start_seconds: self.seconds,
            rate,
            span: (start, end),
            samples,
        };
        let count = u32::try_from(pcm.samples.len()).unwrap_or(u32::MAX);
        self.seconds += f64::from(count) / f64::from(rate);
        let slices = pcm.samples.chunks(SLICE).map(<[i16]>::to_vec);
        let slices = slices.collect::<Vec<_>>();
        if out.send(Part::Pcm(pcm)).await.is_err() {
            return Ok(());
        }
        for slice in slices {
            let audio = encoder.push(&slice).ok_or(UNAVAILABLE)?;
            if !audio.is_empty() && out.send(Part::Audio(Bytes::from(audio))).await.is_err() {
                return Ok(());
            }
        }
        Ok(())
    }
}

impl Speech {
    /// Whether words can be timed here: the model that does is installed.
    async fn times_words(&self) -> bool {
        self.word_timing()
            .await
            .is_some_and(|install| install["state"] == "installed")
    }
}

/// Times one reply's words from its audio, a stretch of text at a time as the
/// audio arrives (`SpeechAligner.session`).
pub(crate) async fn time(speech: Arc<Speech>, text: String, language: String, mut timed: Timed) {
    let code = js_base(&language);
    let language = if code == "auto" {
        "und".to_owned()
    } else {
        code
    };
    let mut session = None;
    let mut pending: Vec<Pcm> = Vec::new();
    while let Some(part) = timed.next().await {
        if session.is_none() {
            let installed = speech.times_words().await;
            // Without a timing model no word is ever timed.
            if !installed {
                timed.untimed();
            }
            session = Some(installed);
        }
        if session != Some(true) {
            continue;
        }
        if pending.first().is_some_and(|first| first.span != part.span) {
            timed.words(align(&speech, &text, &language, &pending).await);
            pending.clear();
        }
        pending.push(part);
    }
    if session == Some(true) && !timed.failed() {
        timed.words(align(&speech, &text, &language, &pending).await);
    }
    timed.untimed();
}

/// `language.toLowerCase().split("-")[0]`.
fn js_base(language: &str) -> String {
    let lower = language.to_lowercase();
    lower.split('-').next().unwrap_or_default().to_owned()
}

/// The words of the stretch `parts` speak, with their times.
async fn align(speech: &Speech, text: &str, language: &str, parts: &[Pcm]) -> Vec<Word> {
    let words = align_span(speech, text, language, parts).await;
    words.unwrap_or_else(|error| {
        tracing::warn!(%error, "word timing failed");
        Vec::new()
    })
}

async fn align_span(
    speech: &Speech,
    text: &str,
    language: &str,
    parts: &[Pcm],
) -> Result<Vec<Word>, ChildError> {
    let Some(first) = parts.first() else {
        return Ok(Vec::new());
    };
    let gone = |_| ChildError::Stopped("word timing is not installed".to_owned());
    let runtime = speech.runtime().ok_or(UNAVAILABLE).map_err(gone)?;
    let ground = Ground::of(speech, &runtime).await.map_err(gone)?;
    let readers = &speech.readers;
    let clock = Arc::clone(&speech.env.get().clock);
    let turn = readers.timing.turn(clock, &readers.closing).await;
    let mut turn = turn.ok_or(UNAVAILABLE).map_err(gone)?;
    tokio::select! {
        () = readers.closing.cancelled() => Ok(Vec::new()),
        words = timed_words(speech, &mut turn, &ground, text, language, first.span, parts) => words,
    }
}

/// The aligner's process, started if none runs.
fn timer<'a>(turn: &'a mut Turn, ground: &Ground) -> Result<&'a mut Worker, ChildError> {
    if !turn
        .held
        .as_mut()
        .is_some_and(|worker| worker.child.alive())
    {
        *turn.held = None;
        *turn.held = Some(ground.start(&[])?);
    }
    let none = || ChildError::Stopped("no aligner runs".to_owned());
    turn.held.as_mut().ok_or_else(none)
}

async fn timed_words(
    speech: &Speech,
    turn: &mut Turn,
    ground: &Ground,
    text: &str,
    language: &str,
    (start, end): (usize, usize),
    parts: &[Pcm],
) -> Result<Vec<Word>, ChildError> {
    let Some(first) = parts.first() else {
        return Ok(Vec::new());
    };
    let rate = f64::from(first.rate);
    let length = parts.iter().map(|part| part.samples.len()).sum::<usize>();
    let length = f64::from(u32::try_from(length).unwrap_or(u32::MAX));
    let begins = first.start_seconds + mp3::ENCODER_DELAY / rate;
    let bounds = json!({ "startSeconds": begins, "endSeconds": begins + length / rate });

    let span = json!({ "kind": "spell", "text": text, "span": { "start": start, "end": end } });
    let worker = timer(turn, ground)?;
    let mut spelled = worker.child.request(span, None).await?;
    let mut aligned = json!([]);
    if spelled["transcript"]
        .as_str()
        .is_some_and(|t| !t.is_empty())
    {
        match aligned_by(speech, turn, ground, &spelled, language, first.rate, parts).await {
            Ok(words) => aligned = words,
            Err(error) => tracing::warn!(%error, "word timing failed"),
        }
    }
    let time = json!({
        "kind": "time",
        "text": text,
        "words": spelled["words"].take(),
        "spelled": spelled["spelled"].take(),
        "aligned": aligned,
        "bounds": bounds,
    });
    let mut timed = timer(turn, ground)?.child.request(time, None).await?;
    let words = serde_json::from_value(timed["words"].take());
    words.map_err(|error| ChildError::Said(error.to_string()))
}

/// What the aligner hears in `parts` of the transcript of `spelled`.
async fn aligned_by(
    speech: &Speech,
    turn: &mut Turn,
    ground: &Ground,
    spelled: &Value,
    language: &str,
    rate: u32,
    parts: &[Pcm],
) -> Result<Value, ChildError> {
    let missing = || ChildError::Said("the word timing model is missing".to_owned());
    let files = speech
        .local
        .files(WORD_TIMING_MODEL_ID)
        .ok_or_else(missing)?;
    let file = files.first().ok_or_else(missing)?;
    let path = speech.store().installed_path(file).await;
    let path = path.ok_or_else(missing)?;
    let worker = timer(turn, ground)?;
    if worker.model.is_none() {
        if let Err(error) = ground.load(worker, "loadAligner", &path).await {
            *turn.held = None;
            return Err(error);
        }
        worker.model = Some(WORD_TIMING_MODEL_ID.to_owned());
    }
    let samples = parts.iter().flat_map(|part| part.samples.iter());
    let samples = samples
        .flat_map(|sample| (f32::from(*sample) / 32_768.0).to_le_bytes())
        .collect::<Vec<_>>();
    let message = json!({
        "kind": "align",
        "request": {
            "audio": { "sampleRate": rate, "channels": 1 },
            "text": spelled["transcript"],
            "language": language,
            "options": spelled["options"],
        },
    });
    let samples = Samples {
        name: "request.audio.samples",
        kind: "f32",
        bytes: &samples,
    };
    let mut reply = worker.child.request(message, Some(samples)).await?;
    Ok(reply["words"].take())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_is_the_models_own() {
        let has = ["en".to_owned(), "pt-BR".to_owned()];
        assert_eq!(language("en-US", &has), Some("en"));
        assert_eq!(language("PT", &has), Some("pt-BR"));
        assert_eq!(language("pt-br", &has), Some("pt-BR"));
        assert_eq!(language("auto", &has), None);
    }

    #[tokio::test]
    async fn no_reading_gets_a_model_that_is_being_removed() {
        let readers = Readers::default();
        let clock: Arc<dyn Clock> = Arc::new(talia_prims::clock::ManualClock::at(0));
        let removing = readers.unload("kokoro-82m").await;
        let next = readers.speaking.turn(clock, &readers.closing);
        tokio::pin!(next);
        tokio::select! {
            biased;
            _ = &mut next => panic!("a reading started during the removal"),
            () = tokio::task::yield_now() => {}
        }
        drop(removing);
        assert!(next.await.is_some());
    }
}
