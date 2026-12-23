//! Dictation while the person speaks (`openStream` of `SpeechService.ts`): one
//! stream at a time, which has the loaded model to itself.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::{Clock, clock};

use crate::engine::child::{ChildError, Samples};
use crate::http::Speech;
use crate::http::dictation::{effective, samples};
use crate::recognizer::{self, Counted, Held, Setup};
use crate::slot::Busy;
use crate::text;
use crate::upload::{Encoding, Options};

/// The most a frame of audio may be: one second of floats.
pub(crate) const MAX_CHUNK: usize = 16_000 * 4;
/// How long a stream that was given up may take to let go of the model, before
/// the model's process is ended instead.
const RESET_WAIT: Duration = Duration::from_millis(2500);

/// How the client sends its audio and what it wants back.
pub(crate) struct Wire {
    pub encoding: Encoding,
    /// Whether the text so far comes with each answer.
    pub partial_text: bool,
}

/// The text so far.
pub(crate) struct Update {
    pub revision: u64,
    /// What will not change and what still may.
    pub text: Option<(String, String)>,
}

pub(crate) struct Stream {
    setup: Setup,
    held: Held,
    _claim: Busy,
    _transcribing: Counted,
    options: Options,
    wire: Wire,
    language: String,
    translate: bool,
    /// The dictionary's terms, and those with the hints before them.
    terms: Vec<String>,
    words: Vec<String>,
    vad: Option<std::path::PathBuf>,
    final_vad: Option<std::path::PathBuf>,
    /// What the model was begun with.
    native: Value,
    /// Whether it was told the words.
    told: bool,
    /// The audio so far, kept only while it may be needed again.
    received: Vec<Vec<u8>>,
    moved: bool,
    revision_base: u64,
    last_revision: u64,
    committed: (String, String),
    clock: Arc<dyn Clock>,
}

fn said(what: &str) -> ChildError {
    ChildError::Said(what.to_owned())
}

impl Stream {
    pub(crate) async fn open(
        speech: &Speech,
        options: Options,
        wire: Wire,
    ) -> Result<Self, ChildError> {
        if speech.unsupported_reason().await.is_some() {
            return Err(said("speech is not supported here"));
        }
        let claim = speech.dictation.claim(|_| false);
        let claim = claim.ok_or_else(|| said("speech is busy"))?;
        let transcribing = speech.recognizer.transcribing();
        let settings = speech.current();
        let model = speech.catalog.selected(&settings.speech_model_id);
        let model = model.ok_or_else(|| said("there is no model"))?;
        let downloading = speech.dictation.transfer();
        if downloading.is_some_and(|download| download.model == model.id) {
            return Err(said("the model is downloading"));
        }
        let language = effective(model, &options.speech_language);
        let setup = speech.setup(&settings, model).await;
        let setup = setup.map_err(|_| said("the model is not installed"))?;
        let clock = Arc::clone(&speech.env.get().clock);
        let held = speech
            .recognizer
            .acquire(&setup, Arc::clone(&clock))
            .await?;
        let mut stream = Self {
            setup,
            held,
            _claim: claim,
            _transcribing: transcribing,
            options,
            wire,
            language,
            translate: false,
            terms: Vec::new(),
            words: Vec::new(),
            vad: None,
            final_vad: None,
            native: Value::Null,
            told: false,
            received: Vec::new(),
            moved: false,
            revision_base: 0,
            last_revision: 0,
            committed: (String::new(), String::new()),
            clock,
        };
        let can = &stream.held.model()?.can;
        let (streaming, long_form) = (can.streaming, can.long_form);
        let filtering = stream.options.speech_silence_filtering;
        if filtering || !(streaming || long_form) {
            stream.vad = speech.silence().await;
        }
        stream.terms = recognizer::terms(stream.held.model()?, &stream.options).await?;
        let hints = stream.options.speech_hints.as_deref().unwrap_or_default();
        let terms = stream.terms.iter().map(String::as_str);
        let words = text::recognition_words(hints, terms, |_| true);
        stream.words = words.into_iter().map(str::to_owned).collect();
        if stream.final_pass() && (filtering || !long_form) {
            stream.final_vad = speech.silence().await;
        }
        if let Err(error) = stream.begin().await {
            stream.move_to_cpu(error).await?;
        }
        Ok(stream)
    }

    /// Streaming decoders take no vocabulary, so a recording with a dictionary
    /// is written down once more when it is over. Hints alone, which come with
    /// nearly every recording, are not worth that.
    fn final_pass(&mut self) -> bool {
        !self.terms.is_empty()
            && self
                .held
                .loaded()
                .is_some_and(|loaded| loaded.can.streaming && loaded.can.vocabulary)
    }

    async fn begin(&mut self) -> Result<(), ChildError> {
        let loaded = self.held.model()?;
        self.translate = self.options.speech_translate_to_english
            && !loaded.can.streaming
            && loaded.can.translation
            && self.language != "en";
        self.told = loaded.can.vocabulary && !self.translate && !self.words.is_empty();
        let mut native = json!({ "timestamps": "none" });
        if let Some(language) = recognizer::spelled(&loaded.can.languages, &self.language) {
            native["language"] = language.into();
        }
        if self.translate {
            native["task"] = "translate".into();
            native["targetLanguage"] = "en".into();
        }
        if self.told {
            native["vocabulary"] = self.words.clone().into();
        }
        self.native = native;
        let begin = json!({
            "kind": "begin",
            "options": self.native,
            "filterSilence": self.options.speech_silence_filtering,
            "vadPath": self.vad,
        });
        loaded.request(begin, None).await?;
        Ok(())
    }

    /// Starts again on the CPU with all the audio so far, once, under `auto`.
    async fn move_to_cpu(&mut self, cause: ChildError) -> Result<Option<Value>, ChildError> {
        if self.moved || !self.held.may_move_to_cpu(&self.setup) {
            return Err(cause);
        }
        tracing::warn!(error = %cause, "live dictation failed; trying on the CPU");
        self.moved = true;
        recognizer::on_the_cpu(&mut self.held, &self.setup).await?;
        self.begin().await?;
        let keep = self.final_pass();
        let mut replay = std::mem::take(&mut self.received);
        let mut last = None;
        for chunk in &replay {
            last = Some(self.ask_feed(chunk).await?);
        }
        if keep {
            std::mem::swap(&mut self.received, &mut replay);
        }
        Ok(last)
    }

    async fn ask_feed(&mut self, floats: &[u8]) -> Result<Value, ChildError> {
        let samples = Samples {
            name: "pcm",
            kind: "f32",
            bytes: floats,
        };
        let feed = json!({ "kind": "feed" });
        self.held.model()?.request(feed, Some(samples)).await
    }

    /// The text with the dictionary's spellings.
    async fn correct(&mut self, text: &str) -> Result<String, ChildError> {
        let correct = json!({
            "kind": "correct",
            "text": text,
            "words": !self.told,
            "dictionary": self.options.speech_custom_words,
        });
        self.held.model()?.text(correct, None).await
    }

    pub(crate) async fn feed(&mut self, audio: &[u8]) -> Result<Update, ChildError> {
        let floats = samples(audio, self.wire.encoding);
        let floats = floats
            .ok_or_else(|| said("that is not audio"))?
            .into_owned();
        let keep = self.final_pass() || !self.moved && self.held.may_move_to_cpu(&self.setup);
        if keep {
            self.received.push(floats.clone());
        }
        let reply = match self.ask_feed(&floats).await {
            Ok(reply) => Some(reply),
            Err(error) => {
                // The chunk is in what is replayed.
                let replayed = self.move_to_cpu(error).await?;
                self.revision_base += self.last_revision;
                self.last_revision = 0;
                self.committed = (String::new(), String::new());
                replayed
            }
        };
        let revision = reply.as_ref().and_then(|r| r.get("revision")?.as_u64());
        if let Some(revision) = revision {
            self.last_revision = revision;
        }
        let revision = self.revision_base + self.last_revision;
        let preview = reply.as_ref().and_then(|reply| reply.get("preview"));
        let part = |name: &str| preview?.get(name)?.as_str().map(str::to_owned);
        let text = match (part("committed"), part("tentative")) {
            (Some(committed), Some(tentative)) if self.wire.partial_text => {
                if committed != self.committed.0 {
                    let corrected = self.correct(&committed).await?;
                    self.committed = (committed, corrected);
                }
                let tentative = self.correct(&tentative).await?;
                Some((self.committed.1.clone(), tentative))
            }
            _ => None,
        };
        Ok(Update { revision, text })
    }

    pub(crate) async fn finish(mut self) -> Result<String, ChildError> {
        let finish = json!({ "kind": "finish" });
        let first = self.held.model()?.text(finish.clone(), None).await;
        let text = match first {
            Ok(text) => text,
            Err(error) => {
                self.move_to_cpu(error).await?;
                self.held.model()?.text(finish, None).await?
            }
        };
        let again = !text.is_empty() && self.final_pass();
        // What stands when writing the recording down again does not work.
        let mut corrected = self.correct(&text).await?;
        if again {
            let recording = std::mem::take(&mut self.received).concat();
            let message = json!({
                "kind": "transcribe",
                "options": self.native,
                "filterSilence": self.options.speech_silence_filtering,
                "vadPath": self.final_vad,
            });
            let samples = Samples {
                name: "pcm",
                kind: "f32",
                bytes: &recording,
            };
            match self.held.model()?.text(message, Some(samples)).await {
                Ok(text) if !text.is_empty() => corrected = self.correct(&text).await?,
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "the recording was not written down again");
                    // A model that failed a run is not used again.
                    self.held.discard();
                }
            }
        }
        let spoken = recognizer::Spoken {
            options: &self.options,
            language: &self.language,
            translate: self.translate,
            terms: &self.terms,
        };
        Ok(recognizer::finish(&self.held, &self.setup, &spoken, corrected).await)
    }

    /// Ends a stream that will not be finished, keeping the model if it lets go
    /// in time.
    pub(crate) async fn abandon(mut self) {
        let reset = async {
            let reset = json!({ "kind": "reset" });
            self.held.model()?.request(reset, None).await
        };
        let done = clock::timeout(self.clock.as_ref(), RESET_WAIT, reset).await;
        if !matches!(done, Some(Ok(_))) {
            self.held.discard();
        }
    }
}
