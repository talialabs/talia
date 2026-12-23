//! "Raw audio" (the web app's `voice-raw-audio`): for a model that hears, the recording itself
//! goes with the message as a file, and no transcription service gets it.

use serde_json::Value;

use crate::dictation::{RATE, s16le};
use crate::places::files::LARGEST_FILE;

/// The most samples that still make a file the server takes.
pub const MOST_SAMPLES: usize = (LARGEST_FILE as usize - HEADER) / 2;

const HEADER: usize = 44;

/// One channel of 16 kHz as a file of 16-bit samples (`encodeSpeechWav`).
#[must_use]
pub fn wav(samples: &[f32]) -> Vec<u8> {
    let data = s16le(samples);
    let length = u32::try_from(data.len()).unwrap_or(u32::MAX - 36);
    let mut file = Vec::with_capacity(HEADER + data.len());
    file.extend(b"RIFF");
    file.extend((length + 36).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    // PCM, one channel.
    file.extend(1u16.to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * 2).to_le_bytes());
    file.extend(2u16.to_le_bytes());
    file.extend(16u16.to_le_bytes());
    file.extend(b"data");
    file.extend(length.to_le_bytes());
    file.extend(data);
    file
}

/// What a recording made at `now` is called (`recordingFile`).
#[must_use]
pub fn name(now: i64) -> String {
    format!("recording-{now}.wav")
}

/// A file of this name is a recording made here, or by the web app.
#[must_use]
pub fn is_recording(name: &str) -> bool {
    let number = name.strip_prefix("recording-");
    let number = number.and_then(|rest| rest.strip_suffix(".wav"));
    number
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|one| one.is_ascii_digit()))
}

/// The server's configuration says that this model of this provider hears a recording.
#[must_use]
pub fn accepts_audio(config: &Value, instance: &str, model: &str) -> bool {
    let providers = config["providers"].as_array().into_iter().flatten();
    let provider = { providers }.find(|one| one["instanceId"] == instance);
    let models = provider.and_then(|one| one["models"].as_array());
    let mut models = models.into_iter().flatten();
    models.any(|one| one["slug"] == model && one["supportsAudioInput"] == true)
}

/// The bars of a recording's waveform (`waveformBars`).
pub const BARS: usize = 36;

/// How long a voice message lasts, in seconds, for a file that is one (`voiceMessageDuration`):
/// its chip is a player, any other file's is not. `None`: an ordinary file.
#[must_use]
pub fn voice_duration(name: &str, mime: &str, size: usize) -> Option<f32> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let moment = |text: &str| text.len() == 13 && digits(text);
    if let Some(stem) = name.strip_suffix(".m4a") {
        let (at, millis) = stem.strip_prefix("recording-")?.split_once('-')?;
        let millis = millis.strip_suffix("ms")?;
        let said = digits(millis) && millis.len() <= 9 && !millis.starts_with('0');
        if size == 0 || !(mime.is_empty() || mime == "audio/mp4") || !moment(at) || !said {
            return None;
        }
        return Some(millis.parse::<f32>().ok()? / 1_000.0);
    }
    let stem = name.strip_suffix(".wav")?;
    let numbered = |text: &str| digits(text) && !text.starts_with('0');
    let ours = stem.strip_prefix("recording-").is_some_and(moment)
        || stem == "Voice"
        || stem.strip_prefix("Voice ").is_some_and(numbered);
    if !(mime.is_empty() || mime == "audio/wav") || !ours || size <= 44 || !size.is_multiple_of(2) {
        return None;
    }
    #[expect(clippy::cast_precision_loss, reason = "a file is at most 50 MB")]
    let samples = ((size - 44) / 2) as f32;
    #[expect(clippy::cast_precision_loss, reason = "16000 is exact")]
    let rate = RATE as f32;
    Some(samples / rate)
}

/// How loud each of the [`BARS`] stretches of a WAV recording is, from 0 to 1 for the loudest
/// (`recordingPeaks`); none for what is not one.
#[must_use]
pub fn peaks(wav: &[u8]) -> Vec<f32> {
    if wav.len() <= 44 || !wav.len().is_multiple_of(2) {
        return Vec::new();
    }
    let samples = &wav[44..];
    let count = samples.len() / 2;
    let energy: Vec<f64> = (0..BARS)
        .map(|bar| {
            let stretch = &samples[2 * (bar * count / BARS)..2 * ((bar + 1) * count / BARS)];
            let (pairs, _) = stretch.as_chunks::<2>();
            let each = pairs
                .iter()
                .map(|pair| f64::from(i16::from_le_bytes(*pair)));
            each.map(|sample| sample * sample).sum()
        })
        .collect();
    let most = energy.iter().copied().fold(1.0, f64::max);
    #[expect(clippy::cast_possible_truncation, reason = "from 0 to 1")]
    let bars = energy
        .iter()
        .map(|one| (one / most).sqrt() as f32)
        .collect();
    bars
}
