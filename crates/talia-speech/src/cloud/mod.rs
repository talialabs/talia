//! The providers of cloud speech (`CloudSpeech.ts`) and their keys, which are
//! settings.

pub(crate) mod catalog;
pub(crate) mod net;
pub(crate) mod sign_in;
pub(crate) mod synthesize;
pub(crate) mod transcribe;

use serde_json::{Value, json};
use talia_contracts::{
    ServerSettings, ServerSettingsFullWireCloudSpeechCredentialsOpenai as Credential,
};
use talia_kernel::{SecretReader, read_secret};
use talia_prims::js;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Openai,
    Xai,
    Openrouter,
    Elevenlabs,
}

impl Provider {
    pub(crate) fn named(name: &str) -> Option<Self> {
        [Self::Openai, Self::Xai, Self::Openrouter, Self::Elevenlabs]
            .into_iter()
            .find(|provider| provider.as_str() == name)
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Xai => "xai",
            Self::Openrouter => "openrouter",
            Self::Elevenlabs => "elevenlabs",
        }
    }

    /// `READ_ALOUD_LABELS`.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Openai => "OpenAI",
            Self::Xai => "Grok TTS",
            Self::Openrouter => "OpenRouter",
            Self::Elevenlabs => "ElevenLabs",
        }
    }
}

/// The key saved for `provider`, or the name of the secret that holds it.
pub(crate) fn credential(settings: &ServerSettings, provider: Provider) -> Option<&Credential> {
    let keys = &settings.cloud_speech_credentials;
    let key = match provider {
        Provider::Openai => &keys.openai,
        Provider::Xai => &keys.xai,
        Provider::Openrouter => &keys.openrouter,
        Provider::Elevenlabs => &keys.elevenlabs,
    };
    match key {
        Credential::TrimmedString(text) if text.as_str().is_empty() => None,
        key => Some(key),
    }
}

/// `CloudSpeechApiKey`: trimmed, at most 4096 visible ASCII characters and not
/// a URL.
pub(crate) fn api_key(text: &str) -> Option<&str> {
    let key = js::trim(text);
    let scheme = key.split_once("://").is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    let visible = key.bytes().all(|byte| (b'!'..=b'~').contains(&byte));
    (!key.is_empty() && key.len() <= 4096 && visible && !scheme).then_some(key)
}

/// The key itself. `Err` is upstream's reason. A secret named in a vault is
/// asked of its provider every time, so that the key sent is never older than
/// what the vault holds.
pub(crate) async fn resolve_key(
    credential: Option<&Credential>,
    secrets: Option<&dyn SecretReader>,
) -> Result<String, &'static str> {
    match credential {
        None => Err("missing-key"),
        Some(Credential::TrimmedString(text)) => api_key(text.as_str())
            .map(str::to_owned)
            .ok_or("unreadable-key"),
        Some(Credential::SecretReference(reference)) => {
            if let Some(secrets) = secrets {
                let named = std::slice::from_ref(reference);
                secrets.invalidate(Some(named)).await;
            }
            let secret = read_secret(secrets, reference).await;
            let secret = secret.map_err(|_| "unreadable-key")?;
            api_key(secret.reveal())
                .map(str::to_owned)
                .ok_or("unreadable-key")
        }
    }
}

/// `CloudSpeechModelId`, OpenRouter's `author/model` names; its own router is
/// not a model.
pub(crate) fn is_model_id(text: &str) -> bool {
    let part = |part: &str, also: &str| {
        part.starts_with(|c: char| c.is_ascii_alphanumeric())
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || also.contains(c))
    };
    (3..=160).contains(&text.len())
        && text.split_once('/').is_some_and(|(author, model)| {
            !author.eq_ignore_ascii_case("openrouter") && part(author, ".-") && part(model, "._-")
        })
}

/// A catalog for reading aloud: what the provider can do, then its models or
/// why there are none.
pub(crate) fn synthesis_catalog(
    provider: Provider,
    models: Result<&[Value], &'static str>,
    word_timing: impl FnOnce() -> Option<Value>,
) -> Value {
    let elevenlabs = provider == Provider::Elevenlabs;
    let mut default = match provider {
        Provider::Xai => "grok-tts",
        Provider::Elevenlabs => "eleven_multilingual_v2",
        Provider::Openai | Provider::Openrouter => "",
    }
    .to_owned();
    if let Ok(models) = models {
        let has = |id| models.iter().any(|model| model["id"] == id);
        if provider == Provider::Openrouter && has(OPENROUTER_DEFAULT_MODEL) {
            OPENROUTER_DEFAULT_MODEL.clone_into(&mut default);
        } else if default.is_empty() {
            let first = models.first().and_then(|model| model["id"].as_str());
            first.unwrap_or_default().clone_into(&mut default);
        }
    }
    let mut catalog = json!({
        "defaultModel": default,
        "apiKeyProvider": provider.as_str(),
        "supportsModelSelection": true,
        "supportsVoiceSelection": true,
        "speedAppliedByProvider": provider == Provider::Xai,
    });
    if elevenlabs {
        catalog["wordTimings"] = "provider".into();
    } else if let Some(timing) = word_timing() {
        catalog["wordTimingModel"] = timing;
    }
    match models {
        Ok(models) => catalog["models"] = models.into(),
        Err(reason) => {
            catalog["error"] = error_message(provider, reason).into();
            catalog["models"] = json!([]);
        }
    }
    catalog
}

/// `SpeechSynthesisError.message`.
fn error_message(provider: Provider, reason: &str) -> String {
    let name = provider.label();
    match reason {
        "missing-key" => format!("Add your {name} API key in Settings → Voice."),
        "key-changed" => format!("The {name} API key changed. Start reading again."),
        "unreadable-key" => format!(
            "Unlock the API key vault on the selected environment. No text was sent to {name}."
        ),
        "rejected-key" => {
            format!("{name} rejected the API key. Check its permissions and billing.")
        }
        "rate-limit" => format!("{name} reached a usage limit. Try again later."),
        _ => format!("{name} could not generate speech. Try again later."),
    }
}

const OPENROUTER_DEFAULT_MODEL: &str = "qwen/qwen-audio-3.0-tts-flash";
