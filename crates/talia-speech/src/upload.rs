//! What a recording is sent as (`decodeSpeechUpload`, `shared/speech.ts`): the
//! length of the options, with the encoding in its two highest bits, the
//! options as JSON, then the audio.

use std::collections::HashSet;

use icu_normalizer::ComposingNormalizerBorrowed;
use serde::Deserialize;
use talia_prims::js;

/// `SPEECH_MAX_OPTIONS_BYTES`.
pub(crate) const MAX_OPTIONS_BYTES: usize = 300_000;

const PCM16_FLAG: u32 = 0x8000_0000;
const M4A_FLAG: u32 = 0x4000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    Float32,
    Pcm16,
    M4a,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CustomWord {
    pub term: String,
    pub aliases: Vec<String>,
}

/// `SpeechTranscriptionOptions`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Options {
    pub speech_language: String,
    #[expect(dead_code, reason = "only a model on this machine translates")]
    pub speech_translate_to_english: bool,
    pub speech_custom_words: Vec<CustomWord>,
    #[serde(default, deserialize_with = "present")]
    pub speech_hints: Option<Vec<String>>,
    pub speech_remove_filler_words: bool,
    #[serde(default, deserialize_with = "present")]
    pub speech_correction_word: Option<String>,
    #[serde(default = "yes")]
    pub speech_silence_filtering: bool,
}

/// A key that may be left out, but not be `null`.
pub(crate) fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    from: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

fn yes() -> bool {
    true
}

fn length(text: &str, least: usize, most: usize) -> bool {
    (least..=most).contains(&js::utf16_len(text))
}

/// The key two spellings share when they are the same word to the dictionary.
fn spelling_key(text: &str) -> String {
    let composed = ComposingNormalizerBorrowed::new_nfc().normalize(js::trim(text));
    js::to_lower_case(&composed)
}

impl Options {
    /// The checks of upstream's schema.
    fn valid(&self) -> bool {
        length(&self.speech_language, 2, 16)
            && valid_words(&self.speech_custom_words)
            && self.speech_hints.as_ref().is_none_or(|hints| {
                hints.len() <= 8 && hints.iter().all(|hint| length(hint, 1, 50))
            })
            && self
                .speech_correction_word
                .as_ref()
                .is_none_or(|word| length(word, 0, 50))
    }
}

/// `SpeechCustomWords`: no two spellings may be the same word.
pub(crate) fn valid_words(words: &[CustomWord]) -> bool {
    let mut spellings = HashSet::new();
    words.len() <= 100
        && words.iter().all(|word| word.aliases.len() <= 8)
        && words
            .iter()
            .flat_map(|word| std::iter::once(&word.term).chain(&word.aliases))
            .all(|spelling| {
                let key = spelling_key(spelling);
                length(spelling, 1, 50) && !key.is_empty() && spellings.insert(key)
            })
}

#[derive(Debug)]
pub(crate) struct Upload<'a> {
    pub audio: &'a [u8],
    pub encoding: Encoding,
    pub options: Options,
}

/// Splits a request's body. `None` is upstream's `invalid_audio`.
pub(crate) fn decode(body: &[u8]) -> Option<Upload<'_>> {
    let header = u32::from_le_bytes(body.get(..4)?.try_into().ok()?);
    let pcm16 = header >= PCM16_FLAG;
    let m4a = !pcm16 && header >= M4A_FLAG;
    let flag = if pcm16 {
        PCM16_FLAG
    } else if m4a {
        M4A_FLAG
    } else {
        0
    };
    let length = usize::try_from(header - flag).ok()?;
    if length > MAX_OPTIONS_BYTES || 4 + length >= body.len() {
        return None;
    }
    let text = std::str::from_utf8(&body[4..4 + length]).ok()?;
    // Into an object first: serde would take an array for a struct too.
    let object: serde_json::Map<String, serde_json::Value> = talia_json::from_str(text).ok()?;
    let options = Options::deserialize(serde_json::Value::Object(object)).ok()?;
    let audio = &body[4 + length..];
    if !options.valid() || (pcm16 && !audio.len().is_multiple_of(2)) {
        return None;
    }
    let encoding = if m4a {
        Encoding::M4a
    } else if pcm16 {
        Encoding::Pcm16
    } else {
        Encoding::Float32
    };
    Some(Upload {
        audio,
        encoding,
        options,
    })
}

/// Whether the bytes begin as an M4A file does (`hasM4aHeader`).
pub(crate) fn has_m4a_header(audio: &[u8]) -> bool {
    audio.len() >= 12 && &audio[4..8] == b"ftyp"
}
