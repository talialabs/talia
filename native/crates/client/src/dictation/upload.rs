//! What a whole recording is sent as (`encodeSpeechPcmRequest`): the length of the options, with
//! the encoding in its highest bits, the options as JSON, then the samples.

use serde::Serialize;
use serde_json::Value;

const PCM16: u32 = 0x8000_0000;

/// How a recording is to be written down (`SpeechTranscriptionOptions`). This app has the
/// language of the web app's preferences; the rest have their defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(into = "Wire")]
pub struct Options {
    /// The language spoken; empty for [`AUTO`](super::AUTO).
    pub language: String,
    /// The project's dictionary.
    pub words: Vec<Value>,
    pub hints: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    speech_language: String,
    speech_translate_to_english: bool,
    speech_custom_words: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    speech_hints: Vec<String>,
    speech_remove_filler_words: bool,
    speech_silence_filtering: bool,
}

impl From<Options> for Wire {
    fn from(options: Options) -> Self {
        Self {
            speech_language: if options.language.is_empty() {
                super::AUTO.to_owned()
            } else {
                options.language
            },
            speech_translate_to_english: false,
            speech_custom_words: options.words,
            speech_hints: options.hints,
            speech_remove_filler_words: true,
            speech_silence_filtering: true,
        }
    }
}

impl Options {
    #[must_use]
    pub fn value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

/// 16-bit little-endian samples of `samples` (`encodeSpeechPcm16`).
#[must_use]
#[expect(clippy::cast_possible_truncation, reason = "within the range")]
pub fn s16le(samples: &[f32]) -> Vec<u8> {
    let whole = |sample: &f32| {
        let sample = f64::from(sample.clamp(-1.0, 1.0));
        let scaled = sample * if sample < 0.0 { 32_768.0 } else { 32_767.0 };
        // `Math.round`: halves go up.
        ((scaled + 0.5).floor() as i16).to_le_bytes()
    };
    samples.iter().flat_map(whole).collect()
}

/// The body of an upload. `pcm16`: the server reads 16-bit samples.
#[must_use]
pub fn request_body(samples: &[f32], options: &Options, pcm16: bool) -> Vec<u8> {
    let options = talia_json::stringify(&options.value());
    let audio = if pcm16 {
        s16le(samples)
    } else {
        samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect()
    };
    let flag = if pcm16 { PCM16 } else { 0 };
    let length = u32::try_from(options.len()).unwrap_or(u32::MAX);
    let mut body = (length | flag).to_le_bytes().to_vec();
    body.extend_from_slice(options.as_bytes());
    body.extend_from_slice(&audio);
    body
}
