//! Dictating into the message field: what the server offers, a recording's way to it and back, and
//! where the words go. As the web app's `speech/` and `client-runtime/src/voice-input`.
//!
//! The app asks with [`Ask`] and hears [`Heard`]. A recording goes where the web app sends it: live
//! over `/ws/voice` to a server that writes speech down itself and can do so while it records,
//! otherwise whole to `/api/voice/transcribe`, or to `/api/voice/cloud/<provider>/transcribe` with
//! the key the server keeps. Dropping a recording ([`Ask::Cancel`]) ends what is under way.

pub mod browser;
pub mod cleanup;
mod desk;
mod device;
mod insert;
mod keys;
mod models;
pub mod order;
mod pcm;
mod upload;
pub mod vocabulary;

use std::io;
use std::sync::Arc;

pub(crate) use desk::{Desk, Wires};
pub use device::{
    AUTO, CLOUD_LANGUAGES, ChosenMicrophone, Shortcut, VoiceDevice, effective_language,
    language_name,
};
pub use insert::{Change, Draft, change, commit};
pub use keys::{ApiKey, KeyFailure};
pub use models::{Change as ModelChange, EngineStatus, Gpu, Model, Models, NO_ANSWER};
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
    /// It can write in English what was said in another language.
    pub translates: bool,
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
    /// The server's speech models; said again while what is said can change by itself.
    Models { number: u64 },
    /// Nobody looks at them any more.
    ModelsUnseen,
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
    /// Has a transcript cleaned ([`cleanup::cleanup_body`]). Answered by [`Heard::Cleaned`].
    Clean { number: u64, body: Value },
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
    /// The cleaned words, or what the server says of why there are none.
    Cleaned(Result<String, String>),
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    /// The recording is kept and [`Ask::Again`] sends it once more.
    pub again: bool,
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

/// What was chosen for each server by itself, before there was one choice for this device.
const EARLIER: &str = "voice.json";
const FILE: &str = "voice-destination.json";

/// What the person has said of where their sound may go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Chosen {
    /// Nothing yet: with a server on this machine, pressing the microphone is consent to it.
    #[default]
    Nothing,
    Off,
    Way(Way),
}

/// Where everything this device dictates goes, whichever server it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    Off,
    Server { environment: String, way: Way },
}

#[derive(Deserialize, Serialize)]
struct Kept {
    environment: String,
    #[serde(flatten)]
    way: Way,
}

impl Destination {
    /// As the server `environment` sees it: what is chosen, and the other server it is at.
    #[must_use]
    pub fn seen_from(&self, environment: &str) -> (Chosen, Option<String>) {
        match self {
            Self::Off => (Chosen::Off, None),
            Self::Server {
                environment: at,
                way,
            } => {
                let other = (at != environment).then(|| at.clone());
                (Chosen::Way(*way), other)
            }
        }
    }
}

impl Store {
    /// Where this device's sound goes; none as long as nothing was chosen for all servers. A choice
    /// that cannot be read sends it nowhere: what was chosen before it does not come back.
    #[must_use]
    pub fn voice_destination(&self) -> Option<Destination> {
        let kept = match std::fs::read_to_string(self.folder().join(FILE)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(_) => return Some(Destination::Off),
            Ok(text) => serde_json::from_str::<Option<Kept>>(&text).ok().flatten(),
        };
        Some(kept.map_or(Destination::Off, |kept| Destination::Server {
            environment: kept.environment,
            way: kept.way,
        }))
    }

    /// Where the sound goes that is dictated to the server `environment`, with the other server
    /// that takes it where it is another. What was chosen for that server alone holds as long as
    /// nothing was chosen for all.
    #[must_use]
    pub fn voice_chosen(&self, environment: &str) -> (Chosen, Option<String>) {
        if let Some(destination) = self.voice_destination() {
            return destination.seen_from(environment);
        }
        let earlier = self.earlier_voice_choices();
        let chosen = match earlier.get(environment) {
            None => Chosen::Nothing,
            Some(Value::Null) => Chosen::Off,
            Some(way) => Way::deserialize(way).map_or(Chosen::Nothing, Chosen::Way),
        };
        (chosen, None)
    }

    fn earlier_voice_choices(&self) -> serde_json::Map<String, Value> {
        let kept = std::fs::read_to_string(self.folder().join(EARLIER)).ok();
        kept.and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Whether anything was ever chosen, for one server or for all.
    #[must_use]
    pub fn has_voice_choice(&self) -> bool {
        self.voice_destination().is_some() || !self.earlier_voice_choices().is_empty()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_voice_destination(&self, destination: &Destination) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        let kept = match destination {
            Destination::Off => None,
            Destination::Server { environment, way } => Some(Kept {
                environment: environment.clone(),
                way: *way,
            }),
        };
        self.put_choice(FILE, serde_json::to_string(&kept)?.as_bytes())
    }
}
