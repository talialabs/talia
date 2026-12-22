//! Writing a recording down through a provider (`CloudSpeech.transcribe`):
//! what each one is sent, and what becomes of its answer.

use std::time::Duration;

use base64::Engine as _;
use http_body_util::{BodyExt as _, Limited};
use serde::Deserialize;
use serde_json::{Value, json};

use super::Provider;
use super::net::Net;
use crate::text;
use crate::upload::{Encoding, Options, Upload, has_m4a_header};

/// The longest a transcription is waited for.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(120);
/// The most of an answer that is read.
const ANSWER_LIMIT: usize = 4 << 20;

/// `cloudSpeechLanguages`: what every provider takes, besides finding out.
const LANGUAGES: &str = "ar bg ca cs da de el en es fa fi fr hi hr hu id it ja ko mk ms nl pl pt ro ru sk sv th tr \
     uk ur vi zh";

/// The sound a provider is sent: WAV, or an M4A as it came.
pub(crate) struct Sound {
    bytes: Vec<u8>,
    m4a: bool,
}

/// A WAV file around 16 kHz mono PCM16 samples (`encodeSpeechWav`).
fn wav(pcm: &[u8]) -> Option<Vec<u8>> {
    let length = u32::try_from(pcm.len()).ok()?;
    let mut file = Vec::with_capacity(44 + pcm.len());
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(length.checked_add(36)?).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    for part in [16u32, 0x0001_0001, 16_000, 32_000, 0x0010_0002] {
        file.extend_from_slice(&part.to_le_bytes());
    }
    file.extend_from_slice(b"data");
    file.extend_from_slice(&length.to_le_bytes());
    file.extend_from_slice(pcm);
    Some(file)
}

/// Float samples as PCM16. `None` for no samples, a part of one, or one that
/// is not a number between -1 and 1.
fn pcm16(floats: &[u8]) -> Option<Vec<u8>> {
    let (samples, rest) = floats.as_chunks::<4>();
    if samples.is_empty() || !rest.is_empty() {
        return None;
    }
    let mut pcm = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        let sample = f64::from(f32::from_le_bytes(*sample));
        if !(-1.0..=1.0).contains(&sample) {
            return None;
        }
        let scaled = sample * if sample < 0.0 { 32_768.0 } else { 32_767.0 };
        // `Math.round`; the value is within an i16.
        #[expect(clippy::cast_possible_truncation, reason = "within an i16")]
        let value = (scaled + 0.5).floor() as i16;
        pcm.extend_from_slice(&value.to_le_bytes());
    }
    Some(pcm)
}

/// The upload's audio as it goes to a provider; `None` is `invalid_audio`.
pub(crate) fn sound(upload: &Upload<'_>) -> Option<Sound> {
    let (bytes, m4a) = match upload.encoding {
        Encoding::M4a => (
            has_m4a_header(upload.audio).then(|| upload.audio.to_vec())?,
            true,
        ),
        Encoding::Pcm16 => {
            let whole = !upload.audio.is_empty() && upload.audio.len().is_multiple_of(2);
            (wav(whole.then_some(upload.audio)?)?, false)
        }
        Encoding::Float32 => (wav(&pcm16(upload.audio)?)?, false),
    };
    Some(Sound { bytes, m4a })
}

/// The language a provider is told, or `auto` (`effectiveSpeechLanguage`).
fn language(intent: &str) -> &str {
    if LANGUAGES.split(' ').any(|language| language == intent) {
        intent
    } else {
        "auto"
    }
}

/// A `multipart/form-data` body.
struct Form {
    boundary: String,
    body: Vec<u8>,
}

impl Form {
    fn new(boundary: &str) -> Self {
        Self {
            boundary: format!("----talia-{boundary}"),
            body: Vec::new(),
        }
    }

    fn part(&mut self, head: &str, content: &[u8]) {
        let start = format!(
            "--{}\r\nContent-Disposition: form-data; {head}\r\n\r\n",
            self.boundary
        );
        self.body.extend_from_slice(start.as_bytes());
        self.body.extend_from_slice(content);
        self.body.extend_from_slice(b"\r\n");
    }

    fn field(&mut self, name: &str, value: &str) {
        // As `FormData` sends a string: its line ends as CR LF.
        let value = value.replace("\r\n", "\n").replace('\r', "\n");
        let value = value.replace('\n', "\r\n");
        self.part(&format!("name=\"{name}\""), value.as_bytes());
    }

    fn file(&mut self, sound: &Sound) {
        let (name, kind) = if sound.m4a {
            ("dictation.m4a", "audio/mp4")
        } else {
            ("dictation.wav", "audio/wav")
        };
        let head = format!("name=\"file\"; filename=\"{name}\"\r\nContent-Type: {kind}");
        self.part(&head, &sound.bytes);
    }

    fn finish(mut self) -> (String, Vec<u8>) {
        let end = format!("--{}--\r\n", self.boundary);
        self.body.extend_from_slice(end.as_bytes());
        let kind = format!("multipart/form-data; boundary={}", self.boundary);
        (kind, self.body)
    }
}

/// `term.split(/\s+/).length`: a run of spaces parts two words once.
fn words(term: &str) -> usize {
    let mut before = false;
    let starts = term.chars().filter(|c| {
        let space = talia_prims::js::is_js_whitespace(*c);
        let was = std::mem::replace(&mut before, space);
        space && !was
    });
    starts.count() + 1
}

/// One request: the provider, the model for OpenRouter, and what was asked.
pub(crate) struct Ask<'a> {
    pub provider: Provider,
    pub model: &'a str,
    pub options: &'a Options,
    pub sound: Sound,
    /// Random, to tell the parts of a form apart.
    pub boundary: &'a str,
}

impl Ask<'_> {
    fn url(&self) -> &'static str {
        match self.provider {
            Provider::Openai => "https://api.openai.com/v1/audio/transcriptions",
            Provider::Xai => "https://api.x.ai/v1/stt",
            Provider::Openrouter => "https://openrouter.ai/api/v1/audio/transcriptions",
            Provider::Elevenlabs => "https://api.elevenlabs.io/v1/speech-to-text",
        }
    }

    /// The content type and the body.
    fn body(&self) -> (String, Vec<u8>) {
        let options = self.options;
        let language = language(&options.speech_language);
        let hints = options.speech_hints.as_deref().unwrap_or_default();
        let terms = || {
            options
                .speech_custom_words
                .iter()
                .map(|word| word.term.as_str())
        };
        if self.provider == Provider::Openrouter {
            let data = base64::engine::general_purpose::STANDARD.encode(&self.sound.bytes);
            let format = if self.sound.m4a { "m4a" } else { "wav" };
            let mut body = json!({
                "model": self.model,
                "input_audio": { "data": data, "format": format },
            });
            if language != "auto" {
                body["language"] = Value::from(language);
            }
            body["provider"] = json!({ "zdr": true });
            return (
                "application/json".to_owned(),
                talia_json::stringify(&body).into_bytes(),
            );
        }
        let mut form = Form::new(self.boundary);
        match self.provider {
            Provider::Elevenlabs => {
                form.field("model_id", "scribe_v3");
                if language != "auto" {
                    form.field("language_code", language);
                }
                // Scribe takes terms of up to 50 characters and five words.
                let takes = |term: &str| talia_prims::js::utf16_len(term) <= 50 && words(term) <= 5;
                for term in text::recognition_words(hints, terms(), takes) {
                    form.field("keyterms", term);
                }
                form.field("tag_audio_events", "false");
            }
            Provider::Openai => {
                form.field("model", "gpt-transcribe");
                if language != "auto" {
                    form.field("languages[]", language);
                }
                let takes = |term: &str| !term.contains(['<', '>', '\r', '\n']);
                for term in text::recognition_words(hints, terms(), takes) {
                    form.field("keywords[]", term);
                }
            }
            Provider::Xai | Provider::Openrouter => {
                form.field("model", "grok-voice-transcribe-2.0");
                if language != "auto" {
                    form.field("language", language);
                }
                for term in text::recognition_words(hints, terms(), |_| true) {
                    form.field("keyterm", term);
                }
                if language != "auto" {
                    form.field("format", "true");
                }
                let cue = options.speech_correction_word.as_deref().unwrap_or("");
                let fillers = !options.speech_remove_filler_words || !cue.is_empty();
                form.field("filler_words", if fillers { "true" } else { "false" });
                if !options.speech_silence_filtering {
                    form.field("vad_threshold", "0");
                }
            }
        }
        // xAI ignores what follows the file.
        form.file(&self.sound);
        form.finish()
    }

    /// The text, with the user's spellings and without filler words; or
    /// upstream's reason.
    pub(crate) async fn send(&self, net: &Net, key: &str) -> Result<String, &'static str> {
        let (kind, body) = self.body();
        let response = net
            .send(self.url(), Some((self.provider, key)), Some((&kind, body)))
            .await
            .map_err(|_| "unavailable")?;
        let status = response.status();
        if !status.is_success() {
            // The number only: a body could say what was sent.
            tracing::warn!(
                provider = self.provider.as_str(),
                status = status.as_u16(),
                "a provider refused a recording"
            );
            return Err(match status.as_u16() {
                429 => "rate-limit",
                401..=403 => "rejected-key",
                404 if self.provider == Provider::Openrouter => "model-unavailable",
                _ => "unavailable",
            });
        }
        #[derive(Deserialize)]
        struct Answer {
            text: String,
        }
        let body = Limited::new(response.into_body(), ANSWER_LIMIT);
        let body = body.collect().await.map_err(|_| "unavailable")?.to_bytes();
        let answer = serde_json::from_slice::<Answer>(&body).map_err(|_| "unavailable")?;
        let options = self.options;
        let mut heard = text::apply_aliases(&answer.text, &options.speech_custom_words);
        if options.speech_remove_filler_words {
            let cue = options.speech_correction_word.as_deref();
            heard = text::remove_filler_words(&heard, language(&options.speech_language), cue);
        }
        Ok(talia_prims::js::trim(&heard).to_owned())
    }
}
