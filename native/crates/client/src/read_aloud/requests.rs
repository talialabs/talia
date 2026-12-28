//! What reading aloud asks of the server, what its answers mean, and how the choice is kept
//! (`ReadAloudSettings`, `SpeechSynthesisCatalog` of the web app's contracts). A server's voice
//! is made by a provider whose key the server holds; the system's voice needs no server.

use std::io;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store::Store;

/// Who reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Off,
    System,
    Xai,
    Openrouter,
    Elevenlabs,
}

impl Provider {
    /// In the order they are offered. The web app's "Local model" is missing: a talia server has
    /// none to run.
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::System,
        Self::Xai,
        Self::Openrouter,
        Self::Elevenlabs,
    ];

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::System => "system",
            Self::Xai => "xai",
            Self::Openrouter => "openrouter",
            Self::Elevenlabs => "elevenlabs",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::System => "System voices",
            Self::Xai => "Grok TTS",
            Self::Openrouter => "OpenRouter",
            Self::Elevenlabs => "ElevenLabs",
        }
    }

    /// Made by the server, from a provider's API.
    #[must_use]
    pub const fn served(self) -> bool {
        matches!(self, Self::Xai | Self::Openrouter | Self::Elevenlabs)
    }
}

/// The speeds that are offered.
pub const SPEEDS: [f32; 4] = [0.75, 1.0, 1.25, 1.5];

/// How this app reads, as the web app keeps it in the browser.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub provider: Provider,
    /// Of a server's voice; empty for the provider's default.
    pub model: String,
    pub voice: String,
    pub speed: f32,
    pub language: String,
    pub skip_code_blocks: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: Provider::Off,
            model: String::new(),
            voice: String::new(),
            speed: 1.0,
            language: "auto".to_owned(),
            skip_code_blocks: true,
        }
    }
}

impl Store {
    /// How reading aloud was last set.
    #[must_use]
    pub fn read_aloud(&self) -> Settings {
        let text = std::fs::read_to_string(self.folder().join("read-aloud.json"));
        let kept = text.ok().and_then(|text| serde_json::from_str(&text).ok());
        kept.unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_read_aloud(&self, settings: &Settings) -> io::Result<()> {
        let _held = self.hold_choices()?;
        let text = serde_json::to_string(settings)?;
        self.put_file("read-aloud.json", text.as_bytes())
    }
}

/// A model of a provider's, with its voices.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub voices: Vec<String>,
    pub voice_names: std::collections::BTreeMap<String, String>,
    pub speed_applied_by_provider: Option<bool>,
}

impl Model {
    /// How a voice is called.
    #[must_use]
    pub fn voice_name<'a>(&'a self, voice: &'a str) -> &'a str {
        self.voice_names.get(voice).map_or(voice, String::as_str)
    }
}

/// The server's own model that times spoken words, for a provider that reports no times
/// (`SpeechSynthesisModelInstall`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Install {
    /// `downloadable`, `downloading`, `verifying` or `installed`.
    pub state: String,
    pub size: u64,
    pub downloaded: Option<u64>,
}

impl Install {
    /// A download of it runs.
    #[must_use]
    pub fn is_coming(&self) -> bool {
        matches!(self.state.as_str(), "downloading" | "verifying")
    }

    #[must_use]
    pub fn percent(&self) -> u64 {
        let done = self.downloaded.unwrap_or(0).saturating_mul(100);
        ((done + self.size / 2).checked_div(self.size).unwrap_or(0)).min(100)
    }
}

/// Starts or stops the download of the word timing model: the path and the body to post there.
#[must_use]
pub fn word_timing(cancel: bool) -> (&'static str, Value) {
    let path = if cancel {
        "/api/voice/synthesis/local/models/cancel"
    } else {
        "/api/voice/synthesis/local/models/download"
    };
    (path, json!({"modelId": "word-timing"}))
}

/// Deletes the word timing model from the server's disk: the path and the body to post there.
#[must_use]
pub fn delete_word_timing() -> (&'static str, Value) {
    let path = "/api/voice/synthesis/local/models/remove";
    (path, json!({"modelId": "word-timing"}))
}

/// What a provider offers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Catalog {
    pub default_model: String,
    pub speed_applied_by_provider: bool,
    /// Why nothing can be read with it, such as a missing key.
    pub error: Option<String>,
    pub models: Vec<Model>,
    pub word_timing_model: Option<Install>,
}

impl Catalog {
    /// The model a reading uses: the one set, or the provider's own.
    #[must_use]
    pub fn model(&self, settings: &Settings) -> Option<&Model> {
        let wanted = if settings.model.is_empty() {
            &self.default_model
        } else {
            &settings.model
        };
        self.models.iter().find(|model| &model.id == wanted)
    }

    /// The speed the provider makes the audio at; the player does the rest.
    #[must_use]
    pub fn made_at(&self, settings: &Settings) -> f32 {
        let model = self.model(settings);
        let by_provider = model
            .and_then(|model| model.speed_applied_by_provider)
            .unwrap_or(self.speed_applied_by_provider);
        if by_provider { settings.speed } else { 1.0 }
    }
}

/// Asks what a provider offers.
#[must_use]
pub fn catalog_path(provider: Provider) -> String {
    format!("/api/voice/synthesis/{}/models", provider.id())
}

/// Starts the speech of a text: the path and the body to post there.
#[must_use]
pub fn start(settings: &Settings, catalog: &Catalog, text: &str) -> (String, Value) {
    let path = format!("/api/voice/synthesis/{}/stream", settings.provider.id());
    let model = if settings.model.is_empty() {
        &catalog.default_model
    } else {
        &settings.model
    };
    let body = json!({
        "text": text,
        "model": model,
        "voice": settings.voice,
        "speed": settings.speed,
        "language": settings.language,
    });
    (path, body)
}

/// Where the started speech is heard; the token alone opens it.
#[must_use]
pub fn audio_path(answer: &Value) -> Option<String> {
    let token = answer["token"].as_str()?;
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("token", token)
        .finish();
    Some(format!("/api/voice/synthesis/audio?{query}"))
}

/// Why the server does not speak, in the web app's words (`SpeechSynthesisError`).
#[must_use]
pub fn refusal(provider: &str, reason: &str) -> String {
    let name = Provider::ALL
        .into_iter()
        .find(|one| one.id() == provider)
        .map_or("The provider", Provider::label);
    match reason {
        "missing-key" => format!("Add your {name} API key in Settings → Voice."),
        "unreadable-key" => format!(
            "Unlock the API key vault on the selected environment. No text was sent to {name}."
        ),
        "key-changed" => format!("The {name} API key changed. Start reading again."),
        "rejected-key" => {
            format!("{name} rejected the API key. Check its permissions and billing.")
        }
        "rate-limit" => format!("{name} reached a usage limit. Try again later."),
        "model-unavailable" => {
            format!("Choose an available {name} speech model in Settings → Voice.")
        }
        "missing-model" => "Download a local speech model in Settings → Voice.".to_owned(),
        _ => format!("{name} could not generate speech. Try again later."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_survives_a_restart_and_a_broken_file_is_the_default() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path());
        assert_eq!(store.read_aloud(), Settings::default());
        let settings = Settings {
            provider: Provider::Xai,
            voice: "ara".to_owned(),
            speed: 1.25,
            ..Settings::default()
        };
        store.keep_read_aloud(&settings).unwrap();
        assert_eq!(store.read_aloud(), settings);
        std::fs::write(folder.path().join("read-aloud.json"), "{").unwrap();
        assert_eq!(store.read_aloud(), Settings::default());
    }

    #[test]
    fn a_speed_the_provider_does_not_apply_is_left_to_the_player() {
        let catalog: Catalog = serde_json::from_value(json!({
            "defaultModel": "quick",
            "speedAppliedByProvider": false,
            "models": [{"id": "quick", "speedAppliedByProvider": true}, {"id": "slow"}],
        }))
        .unwrap();
        let mut settings = Settings {
            speed: 1.5,
            ..Settings::default()
        };
        assert_eq!(catalog.made_at(&settings), 1.5);
        settings.model = "slow".to_owned();
        assert_eq!(catalog.made_at(&settings), 1.0);
    }
}
