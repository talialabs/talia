//! The providers of cloud speech (`CloudSpeech.ts`) and their keys, which are
//! settings.

use serde_json::{Value, json};
use talia_contracts::{
    ServerSettings, ServerSettingsFullWireCloudSpeechCredentialsOpenai as Credential,
};
use talia_prims::js;

use crate::local;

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

/// A provider's catalog for reading aloud before its models are known: what it
/// can do, and why there are none.
pub(crate) fn catalog_without_models(provider: Provider, keyed: bool) -> Value {
    let elevenlabs = provider == Provider::Elevenlabs;
    let default = match provider {
        Provider::Xai => "grok-tts",
        Provider::Elevenlabs => "eleven_multilingual_v2",
        Provider::Openai | Provider::Openrouter => "",
    };
    let mut catalog = json!({
        "defaultModel": default,
        "apiKeyProvider": provider.as_str(),
        "supportsModelSelection": true,
        "supportsVoiceSelection": true,
        "speedAppliedByProvider": provider == Provider::Xai,
    });
    if elevenlabs {
        catalog["wordTimings"] = "provider".into();
    } else if let Some(timing) = local::word_timing() {
        catalog["wordTimingModel"] = timing;
    }
    catalog["error"] = if keyed || provider == Provider::Openrouter {
        format!(
            "{} could not generate speech. Try again later.",
            provider.label()
        )
        .into()
    } else {
        format!("Add your {} API key in Settings → Voice.", provider.label()).into()
    };
    catalog["models"] = json!([]);
    catalog
}
