//! A text read by a provider (`CloudSpeech.stream`): the text goes in pieces,
//! the next asked for while one plays, and their audio comes as one stream of
//! MP3 with the words or the loudness that go with it.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use http_body_util::BodyExt as _;
use hyper::body::{Bytes, Incoming};
use hyper::header::CONTENT_TYPE;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use talia_prims::{Clock, clock, js};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::Provider;
use crate::http::Speech;
use crate::mp3;
use crate::words::{Aligner, Span, Word, split_spans};

/// The longest piece asked for at once.
const PIECE: usize = 1000;
/// The longest a piece's answer may take to begin.
const ANSWER: Duration = Duration::from_secs(120);
/// The longest its body may stall.
const STALL: Duration = Duration::from_secs(30);
/// `MAX_SYNTHESIS_BYTES`.
const MOST_BYTES: usize = 32 << 20;
/// George, a voice every ElevenLabs account has.
const ELEVENLABS_VOICE: &str = "JBFqnCBsd6RMkjVDRZzb";
const XAI_RATE: u32 = 24_000;
/// `READ_ALOUD_LEVEL_INTERVAL_MS` and the meter's gain.
const LEVEL_MILLIS: u32 = 50;
const LEVEL_GAIN: f64 = 8.0;

/// What a request to read asks for.
#[derive(Clone, Deserialize)]
pub(crate) struct Request {
    pub text: String,
    pub model: String,
    pub voice: String,
    pub speed: f64,
    pub language: String,
    #[serde(default)]
    pub from: Option<u64>,
}

/// How loud the audio is at a time (`SpeechSynthesisLevel`).
#[derive(Clone, Copy, Debug, Serialize)]
pub(crate) struct Level {
    pub seconds: f64,
    pub level: f64,
}

/// Mono PCM16 that the audio was encoded from, for its loudness and for
/// timing words it lacks.
pub(crate) struct Pcm {
    pub samples: Vec<i16>,
    pub rate: u32,
    /// Where it starts in the reply's audio, without the encoder's delay.
    pub start_seconds: f64,
    /// The text it speaks, in UTF-16 units of the request's.
    pub span: (usize, usize),
}

impl Pcm {
    pub(crate) fn copy(&self) -> Self {
        Self {
            samples: self.samples.clone(),
            ..*self
        }
    }
}

/// What comes of a text, in the order it plays.
pub(crate) enum Part {
    Audio(Bytes),
    Words(Vec<Word>),
    Pcm(Pcm),
}

/// Why the reading ends early, as upstream names it.
pub(crate) type Reason = &'static str;

/// `Math.round` to thousandths.
pub(crate) fn thousandths(seconds: f64) -> f64 {
    (seconds * 1000.0 + 0.5).floor() / 1000.0
}

/// The meter's level of each interval of PCM starting at `start`.
pub(crate) fn levels(pcm: &[i16], rate: u32, start: f64) -> Vec<Level> {
    let window = usize::try_from((rate * LEVEL_MILLIS + 500) / 1000).unwrap_or(1);
    let window = window.max(1);
    let count = |samples: usize| f64::from(u32::try_from(samples).unwrap_or(u32::MAX));
    pcm.chunks(window)
        .enumerate()
        .map(|(index, chunk)| {
            let sum = chunk
                .iter()
                .map(|sample| (f64::from(*sample) / 32_768.0).powi(2))
                .sum::<f64>();
            let middle = count(index * window) + count(chunk.len()) / 2.0;
            let level = ((sum / count(chunk.len())).sqrt() * LEVEL_GAIN).min(1.0);
            Level {
                seconds: thousandths(start + middle / f64::from(rate)),
                level: (level * 100.0 + 0.5).floor() / 100.0,
            }
        })
        .collect()
}

/// A task that ends when nobody waits for it any more.
struct Held<T>(JoinHandle<T>);

impl<T> Drop for Held<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How the PCM of an answer is laid out, when it is PCM.
fn pcm_format(provider: Provider, content_type: &str) -> Option<(u32, u16)> {
    match provider {
        Provider::Xai => Some((XAI_RATE, 1)),
        Provider::Openrouter => {
            let mut parts = content_type.split(';');
            let kind = parts.next().unwrap_or_default().to_ascii_lowercase();
            if !matches!(kind.trim_end(), "audio/pcm" | "audio/l16") {
                return None;
            }
            let (mut rate, mut channels) = (None, None);
            for part in parts {
                let Some((name, value)) = part.split_once('=') else {
                    continue;
                };
                let value = js::trim(value).parse::<u32>().unwrap_or(0);
                match js::trim(name).to_ascii_lowercase().as_str() {
                    "rate" => rate = rate.or(Some(value)),
                    "channels" => channels = channels.or(Some(value)),
                    _ => {}
                }
            }
            let channels = u16::try_from(channels.unwrap_or(1)).unwrap_or(0);
            Some((rate.unwrap_or(24_000), channels))
        }
        Provider::Openai | Provider::Elevenlabs => None,
    }
}

/// The address and the body of the request for `text`.
async fn asking(
    speech: &Speech,
    provider: Provider,
    request: &Request,
    text: &str,
) -> Result<(String, Value), Reason> {
    Ok(match provider {
        Provider::Xai | Provider::Openai => {
            let voice = if request.voice.is_empty() {
                "eve"
            } else {
                &request.voice
            };
            let body = json!({
                "text": text,
                "voice_id": voice,
                "language": request.language,
                "speed": request.speed,
                // PCM, so the loudness can be measured; encoded to MP3 here.
                "output_format": { "codec": "pcm", "sample_rate": XAI_RATE },
            });
            ("https://api.x.ai/v1/tts".to_owned(), body)
        }
        Provider::Openrouter => {
            if request.model.is_empty() {
                return Err("model-unavailable");
            }
            let mut voice = Some(request.voice.clone()).filter(|voice| !voice.is_empty());
            if voice.is_none() {
                let time = Arc::clone(&speech.env.get().clock);
                let listed = speech
                    .catalogs
                    .voices(&speech.net, time.as_ref(), provider, None);
                voice = listed
                    .await?
                    .iter()
                    .find(|model| model["id"] == request.model.as_str())
                    .and_then(|model| model["voices"][0].as_str().map(str::to_owned));
            }
            let mut body = json!({ "input": text, "model": request.model });
            if let Some(voice) = voice {
                body["voice"] = voice.into();
            }
            body["response_format"] = "pcm".into();
            ("https://openrouter.ai/api/v1/audio/speech".to_owned(), body)
        }
        Provider::Elevenlabs => {
            let voice = if request.voice.is_empty() {
                ELEVENLABS_VOICE
            } else {
                &request.voice
            };
            let voice = js::encode_uri_component(voice).map_err(|_| "unavailable")?;
            let model = if request.model.is_empty() {
                "eleven_multilingual_v2"
            } else {
                &request.model
            };
            let url = format!(
                "https://api.elevenlabs.io/v1/text-to-speech/{voice}/stream/with-timestamps\
                 ?output_format=mp3_44100_64"
            );
            (url, json!({ "text": text, "model_id": model }))
        }
    })
}

/// The key to send now.
async fn key(speech: &Speech, provider: Provider) -> Result<String, Reason> {
    let settings = speech.settings.get().current();
    let secrets = speech.secrets.get().map(Arc::as_ref);
    super::resolve_key(super::credential(&settings, provider), secrets).await
}

/// Sends one piece's request and returns its answer once it begins.
async fn answer(
    speech: Arc<Speech>,
    provider: Provider,
    request: Request,
    text: String,
) -> Result<hyper::Response<Incoming>, Reason> {
    let time = Arc::clone(&speech.env.get().clock);
    let sending = async {
        let (url, body) = asking(&speech, provider, &request, &text).await?;
        // Read after the body is built, which may have read a catalog, so the
        // key is the one saved now.
        let key = key(&speech, provider).await?;
        let body = talia_json::stringify(&body).into_bytes();
        let response = speech
            .net
            .send(
                &url,
                Some((provider, &key)),
                Some(("application/json", body)),
            )
            .await
            .map_err(|_| "unavailable")?;
        let status = response.status();
        if status.is_success() {
            Ok(response)
        } else {
            // The number only: a body could say what was sent.
            tracing::warn!(
                provider = provider.as_str(),
                status = status.as_u16(),
                "a provider refused to read"
            );
            Err(super::catalog::synthesis_reason(Some(status.as_u16())))
        }
    };
    let sent = clock::timeout(time.as_ref(), ANSWER, sending).await;
    sent.unwrap_or(Err("unavailable"))
}

/// An answer's body, chunk by chunk.
struct Chunks {
    body: Incoming,
    time: Arc<dyn Clock>,
    size: usize,
}

impl Chunks {
    async fn next(&mut self) -> Result<Option<Bytes>, Reason> {
        loop {
            let frame = clock::timeout(self.time.as_ref(), STALL, self.body.frame());
            let Some(frame) = frame.await.ok_or("unavailable")? else {
                return Ok(None);
            };
            let frame = frame.map_err(|_| "unavailable")?;
            if let Ok(data) = frame.into_data() {
                self.size += data.len();
                if self.size > MOST_BYTES {
                    return Err("unavailable");
                }
                return Ok(Some(data));
            }
        }
    }
}

/// Where a piece stands in the whole: in the text and in the audio.
struct Piece<'a> {
    span: &'a Span,
    after: f64,
    duration: mp3::Duration,
}

/// Where the parts go. Sending fails when nobody listens any more.
struct Out(mpsc::Sender<Part>);

impl Out {
    async fn send(&self, part: Part) -> Result<(), Reason> {
        self.0.send(part).await.map_err(|_| "unavailable")
    }

    async fn audio(&self, piece: &mut Piece<'_>, audio: Vec<u8>) -> Result<(), Reason> {
        if audio.is_empty() {
            return Ok(());
        }
        piece.duration.push(&audio);
        self.send(Part::Audio(audio.into())).await
    }

    async fn words(&self, piece: &Piece<'_>, mut words: Vec<Word>) -> Result<(), Reason> {
        if words.is_empty() {
            return Ok(());
        }
        for word in &mut words {
            word.start += piece.span.start;
            word.end += piece.span.start;
            word.start_seconds += piece.after;
            word.end_seconds += piece.after;
        }
        self.send(Part::Words(words)).await
    }

    /// A provider's PCM, encoded as it arrives.
    async fn encoded(
        &self,
        piece: &mut Piece<'_>,
        chunks: &mut Chunks,
        (rate, channels): (u32, u16),
    ) -> Result<(), Reason> {
        if !mp3::encodable(rate, channels) {
            return Err("unavailable");
        }
        let mut encoder = mp3::Encoder::new(rate);
        let frame = usize::from(channels) * 2;
        let mut pending = Vec::new();
        let mut samples = 0u32;
        while let Some(chunk) = chunks.next().await? {
            pending.extend_from_slice(&chunk);
            let whole = pending.len() - pending.len() % frame;
            let pcm = mono(&pending[..whole], channels);
            pending.drain(..whole);
            if pcm.is_empty() {
                continue;
            }
            let start_seconds = piece.after + f64::from(samples) / f64::from(rate);
            samples = samples.saturating_add(u32::try_from(pcm.len()).unwrap_or(u32::MAX));
            let audio = encoder.push(&pcm).ok_or("unavailable")?;
            let start = piece.span.start;
            self.send(Part::Pcm(Pcm {
                samples: pcm,
                rate,
                start_seconds,
                span: (start, start + js::utf16_len(&piece.span.text)),
            }))
            .await?;
            self.audio(piece, audio).await?;
        }
        let rest = encoder.finish();
        self.audio(piece, rest).await
    }

    /// ElevenLabs' lines of audio with the times of its characters.
    async fn aligned(
        &self,
        piece: &mut Piece<'_>,
        chunks: &mut Chunks,
        text: &str,
    ) -> Result<(), Reason> {
        let mut words = Aligner::new(text);
        let mut pending = Vec::new();
        loop {
            let chunk = chunks.next().await?;
            let ended = chunk.is_none();
            match chunk {
                Some(chunk) => pending.extend_from_slice(&chunk),
                None => pending.push(b'\n'),
            }
            while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                let line = pending.drain(..=end).collect::<Vec<_>>();
                let line = String::from_utf8_lossy(&line);
                let line = js::trim(&line);
                if line.is_empty() {
                    continue;
                }
                let line = serde_json::from_str::<Line>(line).map_err(|_| "unavailable")?;
                let audio = match line.audio_base64 {
                    Some(audio) => base64::engine::general_purpose::STANDARD
                        .decode(audio)
                        .map_err(|_| "unavailable")?,
                    None => Vec::new(),
                };
                let spoken = line.alignment.map(|alignment| words.push(&alignment));
                self.words(piece, spoken.unwrap_or_default()).await?;
                self.audio(piece, audio).await?;
            }
            if ended {
                break;
            }
        }
        self.words(piece, words.end()).await
    }
}

/// One line of ElevenLabs' answer. `alignment` follows the request's text,
/// where the normalized one follows ElevenLabs' rewrite of it.
#[derive(Deserialize)]
struct Line {
    audio_base64: Option<String>,
    #[serde(default)]
    alignment: Option<crate::words::Alignment>,
}

/// Little-endian PCM16 of one or two channels as mono samples.
fn mono(pcm: &[u8], channels: u16) -> Vec<i16> {
    let (samples, _) = pcm.as_chunks::<2>();
    let samples = samples.iter().map(|bytes| i16::from_le_bytes(*bytes));
    if channels == 1 {
        return samples.collect();
    }
    let samples = samples.collect::<Vec<_>>();
    let (pairs, _) = samples.as_chunks::<2>();
    pairs
        .iter()
        .map(|[left, right]| {
            let mean = (f64::from(*left) + f64::from(*right)) / 65_536.0;
            let scaled = mean * if mean < 0.0 { 32_768.0 } else { 32_767.0 };
            // As an `Int16Array` stores it: towards zero.
            #[expect(clippy::cast_possible_truncation, reason = "within an i16")]
            let sample = scaled as i16;
            sample
        })
        .collect()
}

/// Reads `request`'s text and sends what comes of it to `out`.
pub(crate) async fn read(
    speech: Arc<Speech>,
    provider: Provider,
    request: Request,
    out: mpsc::Sender<Part>,
) -> Result<(), Reason> {
    let out = Out(out);
    let spans = split_spans(&request.text, PIECE);
    let ask = |span: &Span| {
        let asked = answer(
            Arc::clone(&speech),
            provider,
            request.clone(),
            span.text.clone(),
        );
        Held(tokio::spawn(asked))
    };
    let mut after = 0.0;
    let mut next = None;
    for (index, span) in spans.iter().enumerate() {
        let mut asked = next.take().unwrap_or_else(|| ask(span));
        next = spans.get(index + 1).map(ask);
        let response = (&mut asked.0).await.map_err(|_| "unavailable")??;
        let content_type = response.headers().get(CONTENT_TYPE);
        let content_type = content_type.and_then(|value| value.to_str().ok());
        let format = pcm_format(provider, content_type.unwrap_or_default());
        let mut chunks = Chunks {
            body: response.into_body(),
            time: Arc::clone(&speech.env.get().clock),
            size: 0,
        };
        let mut piece = Piece {
            span,
            after,
            duration: mp3::Duration::default(),
        };
        match format {
            Some(format) => out.encoded(&mut piece, &mut chunks, format).await?,
            None if provider == Provider::Elevenlabs => {
                out.aligned(&mut piece, &mut chunks, &span.text).await?;
            }
            None => {
                while let Some(chunk) = chunks.next().await? {
                    piece.duration.push(&chunk);
                    out.send(Part::Audio(chunk)).await?;
                }
            }
        }
        after += piece.duration.seconds;
    }
    Ok(())
}
