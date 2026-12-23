//! What this device says of dictation, whichever server writes: the language spoken and the
//! microphone (the web app's `speechLanguage` and its microphone order).

use std::io;

use serde::{Deserialize, Serialize};

use crate::store::Store;

const FILE: &str = "voice-device.json";

/// No language said: the model or the provider finds it.
pub const AUTO: &str = "auto";

/// The languages of a provider, which also finds them by itself (`cloudSpeechLanguages`).
pub const CLOUD_LANGUAGES: [(&str, &str); 34] = [
    ("ar", "Arabic"),
    ("bg", "Bulgarian"),
    ("ca", "Catalan"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("de", "German"),
    ("el", "Greek"),
    ("en", "English"),
    ("es", "Spanish"),
    ("fa", "Persian"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("hi", "Hindi"),
    ("hr", "Croatian"),
    ("hu", "Hungarian"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("mk", "Macedonian"),
    ("ms", "Malay"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sk", "Slovak"),
    ("sv", "Swedish"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("vi", "Vietnamese"),
    ("zh", "Chinese"),
];

/// A language's name; of one the table has none for, its code.
#[must_use]
pub fn language_name(code: &str) -> String {
    let known = CLOUD_LANGUAGES.iter().find(|(one, _)| *one == code);
    known.map_or_else(|| code.to_uppercase(), |(_, name)| (*name).to_owned())
}

/// Which language a preference means for something that speaks `languages`
/// (`effectiveSpeechLanguage`).
#[must_use]
pub fn effective_language<'a>(languages: &'a [String], detects: bool, wanted: &'a str) -> &'a str {
    if let [only] = languages {
        return only;
    }
    if wanted != AUTO && languages.iter().any(|one| one == wanted) {
        return wanted;
    }
    if detects {
        return AUTO;
    }
    let english = languages.iter().find(|one| *one == "en");
    english
        .or_else(|| languages.first())
        .map_or(AUTO, |one| one)
}

/// A microphone the person chose, with the name it had.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct ChosenMicrophone {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct VoiceDevice {
    pub language: String,
    /// None: whatever the system records with.
    pub microphone: Option<ChosenMicrophone>,
}

impl Default for VoiceDevice {
    fn default() -> Self {
        Self {
            language: AUTO.to_owned(),
            microphone: None,
        }
    }
}

impl Store {
    #[must_use]
    pub fn voice_device(&self) -> VoiceDevice {
        let kept = std::fs::read_to_string(self.folder().join(FILE)).ok();
        let kept = kept.and_then(|text| serde_json::from_str(&text).ok());
        kept.unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_voice_device(&self, device: &VoiceDevice) -> io::Result<()> {
        std::fs::create_dir_all(self.folder())?;
        std::fs::write(self.folder().join(FILE), serde_json::to_string(device)?)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn the_language_is_the_one_the_web_app_would_take() {
        let text = include_str!("../../tests/upstream/expected/voice_language.json");
        let expected: Value = serde_json::from_str(text).expect("JSON");
        let cloud = serde_json::to_value(&CLOUD_LANGUAGES[..]).expect("a value");
        assert_eq!(cloud, expected["cloud"]);
        let cases = expected["cases"].as_array().expect("cases");
        assert!(!cases.is_empty());
        for case in cases {
            let languages: Vec<String> =
                serde_json::from_value(case["languages"].clone()).expect("languages");
            let detects = case["supportsLanguageDetection"] == true;
            let wanted = case["intent"].as_str().expect("an intent");
            let means = effective_language(&languages, detects, wanted);
            assert_eq!(means, case["means"], "{case}");
        }
    }
}
