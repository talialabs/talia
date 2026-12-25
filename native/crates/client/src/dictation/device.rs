//! What this device says of dictation, whichever server writes: the language spoken and the
//! microphone (the web app's `speechLanguage` and its microphone order).

use std::io;

use serde::{Deserialize, Serialize};

use super::order::{Entry, order};
use super::vocabulary::Word;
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

/// A file of an earlier version has not every field: one it lacks is the default, never a reason
/// to forget the file.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct VoiceDevice {
    pub language: String,
    /// The one microphone chosen before there was an order of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone: Option<ChosenMicrophone>,
    /// The order they are preferred in, as it was saved (`voiceMicrophones`).
    #[serde(default)]
    pub microphones: Vec<Entry>,
    /// Names and terms to spell the person's way (`speechCustomWords`).
    #[serde(default, rename = "speechCustomWords")]
    pub words: Vec<Word>,
    #[serde(default, rename = "speechTranslateToEnglish")]
    pub translate: bool,
    #[serde(default = "on", rename = "speechSilenceFiltering")]
    pub silence_filtering: bool,
    #[serde(default = "on", rename = "speechRemoveFillerWords")]
    pub remove_fillers: bool,
    /// Words are written while they are said, where the model can.
    #[serde(default = "on", rename = "speechStreaming")]
    pub streaming: bool,
    /// "Show words while dictating": they are seen as they come (`voice-live-preview`).
    #[serde(default = "on", rename = "voiceLivePreview")]
    pub live_words: bool,
    #[serde(rename = "voiceShortcutMode", default)]
    pub shortcut: Shortcut,
    /// The person's word that transcripts and the draft near them may go to the cleanup model.
    #[serde(default)]
    pub cleanup: bool,
    /// Counts the times that word was given: a recording is cleaned only under the one it began
    /// with.
    #[serde(default)]
    pub cleanup_grant: u64,
    /// Cleanup follows the person's own instructions (`speechPostProcessingPrompt`).
    #[serde(default)]
    pub own_instructions: bool,
    #[serde(default)]
    pub instructions: String,
    /// The word said to mark a correction (`speechCorrectionWord`).
    #[serde(default)]
    pub cue: String,
    /// "Raw audio": a recording is attached instead of written down, where the model hears it.
    /// None until the person was told of it or chose (`voice-raw-audio`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_audio: Option<bool>,
}

fn on() -> bool {
    true
}

/// What a held shortcut does when it is let go (`voiceShortcutMode`).
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Shortcut {
    /// Held long, it records while held; tapped, it starts and stops.
    #[default]
    Auto,
    Hold,
    Toggle,
}

impl VoiceDevice {
    /// "Clean up transcripts".
    pub fn switch_cleanup(&mut self) {
        self.cleanup = !self.cleanup;
        self.cleanup_grant += u64::from(self.cleanup);
    }

    /// The microphones, preferred first.
    #[must_use]
    pub fn order(&self) -> Vec<Entry> {
        let legacy = self.microphone.as_ref();
        let mut order = order(&self.microphones, legacy.map(|one| one.id.as_str()));
        // The one chosen before keeps the name it had.
        if self.microphones.is_empty()
            && let Some(Entry::Device { label, .. }) = order.first_mut()
            && let Some(legacy) = legacy
        {
            label.clone_from(&legacy.name);
        }
        order
    }

    pub fn set_order(&mut self, order: Vec<Entry>) {
        self.microphones = order;
        self.microphone = None;
    }
}

impl Default for VoiceDevice {
    fn default() -> Self {
        Self {
            language: AUTO.to_owned(),
            microphone: None,
            microphones: Vec::new(),
            words: Vec::new(),
            translate: false,
            silence_filtering: true,
            remove_fillers: true,
            streaming: true,
            live_words: true,
            shortcut: Shortcut::Auto,
            cleanup: false,
            cleanup_grant: 0,
            own_instructions: false,
            instructions: String::new(),
            cue: String::new(),
            raw_audio: None,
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

    /// Changes what is kept, over what another window or app has written. What it then is, and
    /// whether it could be kept.
    pub fn change_voice_device(
        &self,
        change: impl FnOnce(&mut VoiceDevice),
    ) -> (VoiceDevice, io::Result<()>) {
        let held = self.hold_choices();
        let mut device = self.voice_device();
        change(&mut device);
        let kept = held.and_then(|_held| {
            let text = serde_json::to_string(&device)?;
            self.put_choice(FILE, text.as_bytes())
        });
        (device, kept)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// Files as earlier versions wrote them: the first one, and the last before cleanup.
    #[test]
    fn a_file_of_an_earlier_version_is_kept() {
        let first = r#"{"language":"de","microphone":{"id":"a","name":"Desk"}}"#;
        let VoiceDevice {
            language,
            microphone,
            microphones,
            words,
            translate,
            silence_filtering,
            remove_fillers,
            streaming,
            live_words,
            shortcut,
            cleanup,
            cleanup_grant,
            own_instructions,
            instructions,
            cue,
            raw_audio,
        } = serde_json::from_str(first).expect("the first form");
        assert_eq!(language, "de");
        assert_eq!(microphone.map(|one| one.name).as_deref(), Some("Desk"));
        assert!(microphones.is_empty() && words.is_empty());
        assert!(!translate && silence_filtering && remove_fillers && streaming && live_words);
        assert_eq!(shortcut, Shortcut::Auto);
        assert!(!cleanup && !own_instructions && cleanup_grant == 0);
        assert!(instructions.is_empty() && cue.is_empty() && raw_audio.is_none());

        let before = r#"{"language":"fr",
            "microphones":[{"kind":"device","deviceId":"b","label":"Lamp"},{"kind":"default"}],
            "speechCustomWords":[{"term":"Talia","aliases":["tally a"]}],
            "speechTranslateToEnglish":true,"speechSilenceFiltering":false,
            "speechRemoveFillerWords":false,"voiceShortcutMode":"toggle"}"#;
        let read: VoiceDevice = serde_json::from_str(before).expect("the form before cleanup");
        assert_eq!(read.language, "fr");
        assert_eq!(read.order().len(), 2);
        assert_eq!(read.words[0].term, "Talia");
        assert!(read.translate && !read.silence_filtering && !read.remove_fillers);
        assert_eq!(read.shortcut, Shortcut::Toggle);
    }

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
