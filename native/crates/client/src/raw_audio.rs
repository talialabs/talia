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
