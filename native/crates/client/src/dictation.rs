//! Dictating into the message field: what the server offers, a recording's way to it and back, and
//! where the words go. As the web app's `speech/` and `client-runtime/src/voice-input`.
//!
//! The app asks with [`Ask`] and hears [`Heard`]. A recording goes where the web app sends it: live
//! over `/ws/voice` to a server that writes speech down itself and can do so while it records,
//! otherwise whole to `/api/voice/transcribe`, or to `/api/voice/cloud/<provider>/transcribe` with
//! the key the server keeps. Dropping a recording ([`Ask::Cancel`]) ends what is under way.

mod desk;
mod device;
mod insert;
mod keys;
mod models;
pub mod order;
mod pcm;
mod upload;

use std::io;
use std::sync::Arc;

pub(crate) use desk::{Desk, Wires};
pub use device::{
    AUTO, CLOUD_LANGUAGES, ChosenMicrophone, VoiceDevice, effective_language, language_name,
};
pub use insert::{Change, Draft, change, commit};
pub use keys::{ApiKey, KeyFailure};
pub use models::{Change as ModelChange, Model, Models, NO_ANSWER};
pub use pcm::{Capture, Heard as Captured, RATE, Resampler};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use upload::{Options, request_body, s16le};

use crate::store::Store;

/// A provider a server can send speech to with the user's key.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Openai,
    Xai,
    Openrouter,
    Elevenlabs,
}

impl Provider {
    pub const ALL: [Self; 4] = [Self::Openai, Self::Xai, Self::Openrouter, Self::Elevenlabs];

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Xai => "xai",
            Self::Openrouter => "openrouter",
            Self::Elevenlabs => "elevenlabs",
        }
    }

    /// `CLOUD_SPEECH_LABELS`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Openai => "OpenAI",
            Self::Xai => "Grok Voice Transcribe",
            Self::Openrouter => "OpenRouter",
            Self::Elevenlabs => "ElevenLabs",
        }
    }

    /// `CLOUD_SPEECH_PROVIDER_NAMES`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Xai => "xAI",
            other => other.label(),
        }
    }
}

/// The model a dictation through OpenRouter starts with (`DEFAULT_OPENROUTER_TRANSCRIPTION_MODEL`).
pub const OPENROUTER_MODEL: &str = "openai/whisper-large-v3-turbo";

/// Where the sound goes.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "way", content = "provider", rename_all = "lowercase")]
pub enum Way {
    /// The server writes it down itself.
    Server,
    /// The server sends it to a provider.
    Cloud(Provider),
}

/// A server's own way of writing speech down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Engine {
    /// It writes while the recording runs.
    pub live: bool,
    /// The live socket reads 16-bit samples.
    pub live_pcm16: bool,
}

/// What a server offers for dictation now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    /// Its own engine, with a model that is ready.
    pub engine: Option<Engine>,
    /// The providers it has a key for.
    pub keys: Vec<Provider>,
    /// The server could write speech down, and has no model for it yet.
    pub no_model: bool,
    /// What the engine's model speaks.
    pub spoken: Option<Spoken>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spoken {
    pub model: String,
    pub languages: Vec<String>,
    /// It finds by itself which of them it hears.
    pub detects: bool,
}

impl Offer {
    /// Where a recording can go, the server's own first.
    #[must_use]
    pub fn ways(&self) -> Vec<Way> {
        let own = self.engine.map(|_| Way::Server);
        own.into_iter()
            .chain(self.keys.iter().map(|key| Way::Cloud(*key)))
            .collect()
    }
}

/// What the server's description says of speech.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub engine: bool,
    pub cloud: bool,
    /// It reads uploads of 16-bit samples.
    pub pcm16: bool,
}

impl Capabilities {
    /// From `environment.capabilities` of the server's configuration.
    #[must_use]
    pub fn read(config: &Value) -> Self {
        let says = |name: &str| config["environment"]["capabilities"][name].as_bool() == Some(true);
        Self {
            engine: says("voiceTranscription"),
            cloud: says("cloudVoiceTranscription"),
            pcm16: says("voicePcm16"),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Ask {
    /// What the server offers. Answered by [`Heard::Offer`].
    Offer {
        number: u64,
        capabilities: Capabilities,
    },
    /// A recording begins.
    Start {
        number: u64,
        way: Way,
        options: Options,
        /// The server reads uploads of 16-bit samples.
        pcm16: bool,
    },
    /// Saves the provider's key on the server, or with none removes it. Answered by
    /// [`Heard::Keyed`].
    Key {
        number: u64,
        provider: Provider,
        key: Option<ApiKey>,
    },
    /// What the microphone heard next, one channel at [`RATE`].
    Audio { number: u64, samples: Arc<[f32]> },
    /// The server's speech models; said again while one is on its way.
    Models { number: u64 },
    /// Changes one of them. Answered by [`Heard::Changed`]; how far a download is, is told as
    /// [`Heard::Models`] with `watched`.
    Model {
        number: u64,
        watched: u64,
        change: ModelChange,
        id: String,
    },
    /// The recording is over: its words are wanted.
    Finish { number: u64 },
    /// The recording that could not be written down, once more.
    Again { number: u64 },
    /// The recording is not wanted any more.
    Cancel { number: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    Offer(Result<Offer, String>),
    Models(Result<Models, String>),
    Changed(Result<(), String>),
    Keyed(Result<(), KeyFailure>),
    /// What a live transcription has so far.
    Partial {
        committed: String,
        tentative: String,
    },
    Transcript(String),
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    /// The recording is kept and [`Ask::Again`] sends it once more.
    pub again: bool,
}

/// The words the server hears as one, which the app adds by itself: the project's name, unless the
/// dictionary has it (`resolveSpeechVocabulary`).
#[must_use]
pub fn hints(words: &[Value], project: &str) -> Vec<String> {
    let key = |spelling: &str| spelling.trim().to_lowercase();
    let known: Vec<String> = words
        .iter()
        .flat_map(|word| {
            let aliases = word["aliases"].as_array().into_iter().flatten();
            std::iter::once(&word["term"]).chain(aliases)
        })
        .filter_map(Value::as_str)
        .map(key)
        .collect();
    let term = project.split_whitespace().collect::<Vec<_>>().join(" ");
    let fits = !term.is_empty() && term.encode_utf16().count() <= 50;
    (fits && !known.contains(&key(&term)))
        .then_some(term)
        .into_iter()
        .collect()
}

/// The project's own dictionary, as the server's settings have it.
#[must_use]
pub fn project_words(config: &Value, project: &str) -> Vec<Value> {
    let settings = &config["settings"];
    let own = &settings["projectSettingsOverrides"][project]["speechProjectCustomWords"];
    let words = if own.is_array() {
        own
    } else {
        &settings["speechProjectCustomWords"]
    };
    words.as_array().cloned().unwrap_or_default()
}

const FILE: &str = "voice.json";

/// What the person has said of where their sound may go, for one server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Chosen {
    /// Nothing yet: on the server's own machine, pressing the microphone is consent to it.
    #[default]
    Nothing,
    Off,
    Way(Way),
}

impl Store {
    /// Where this device's sound may go when it dictates to the server `environment`.
    #[must_use]
    pub fn voice_choice(&self, environment: &str) -> Chosen {
        let kept = std::fs::read_to_string(self.folder().join(FILE)).ok();
        let kept: Option<Value> = kept.and_then(|text| serde_json::from_str(&text).ok());
        match kept.as_ref().and_then(|all| all.get(environment)) {
            None => Chosen::Nothing,
            Some(Value::Null) => Chosen::Off,
            Some(way) => Way::deserialize(way).map_or(Chosen::Nothing, Chosen::Way),
        }
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_voice_choice(&self, environment: &str, chosen: Chosen) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        let file = self.folder().join(FILE);
        let mut all: serde_json::Map<String, Value> = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        match chosen {
            Chosen::Way(way) => all.insert(environment.to_owned(), serde_json::to_value(way)?),
            Chosen::Off => all.insert(environment.to_owned(), Value::Null),
            Chosen::Nothing => all.remove(environment),
        };
        self.put_file(FILE, serde_json::to_string(&all)?.as_bytes())
    }
}
