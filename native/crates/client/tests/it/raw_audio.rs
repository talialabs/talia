//! "Raw audio": the file of a recording, and which models are said to hear it.

use serde_json::{Value, json};
use talia_native_client::raw_audio::{
    MOST_SAMPLES, accepts_audio, is_recording, name, peaks, voice_duration, wav,
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What the web app's `encodeSpeechWav` gives (`tests/upstream/raw_audio.mjs`).
#[test]
fn the_file_is_the_web_apps() {
    let text = include_str!("../upstream/expected/raw_audio.json");
    let expected: Value = serde_json::from_str(text).expect("JSON");
    let cases = expected["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 3);
    for case in cases {
        let samples: Vec<f32> = serde_json::from_value(case["samples"].clone()).expect("samples");
        assert_eq!(hex(&wav(&samples)), case["wav"].as_str().expect("a file"));
    }
}

/// `voiceMessageDuration` and `recordingPeaks`.
#[test]
fn a_voice_message_and_its_waveform_are_the_web_apps() {
    let text = include_str!("../upstream/expected/raw_audio.json");
    let expected: Value = serde_json::from_str(text).expect("JSON");
    let files = expected["files"].as_array().expect("files");
    assert_eq!(files.len(), 20);
    for file in files {
        let name = file["name"].as_str().expect("a name");
        let mime = file["mimeType"].as_str().expect("a type");
        let size = file["sizeBytes"].as_u64().expect("a size") as usize;
        let seconds = file["seconds"].as_f64().map(|seconds| seconds as f32);
        assert_eq!(voice_duration(name, mime, size), seconds, "{name} {mime}");
    }
    let waveforms = expected["waveforms"].as_array().expect("waveforms");
    assert_eq!(waveforms.len(), 7);
    for case in waveforms {
        let samples: Vec<f32> = serde_json::from_value(case["samples"].clone()).expect("samples");
        let theirs: Vec<f32> = serde_json::from_value(case["peaks"].clone()).expect("peaks");
        let ours = peaks(&wav(&samples));
        assert_eq!(ours.len(), theirs.len(), "{} samples", samples.len());
        for (ours, theirs) in ours.iter().zip(theirs) {
            assert!((ours - theirs).abs() < 1e-6, "{ours} {theirs}");
        }
    }
}

#[test]
fn a_recording_is_known_by_its_name() {
    assert_eq!(name(1_700_000_000_000), "recording-1700000000000.wav");
    assert!(is_recording(&name(5)));
    for other in [
        "recording-.wav",
        "recording-5.mp3",
        "recording-of-us.wav",
        "a.wav",
    ] {
        assert!(!is_recording(other), "{other}");
    }
    // The longest recording is a file the server still takes.
    let most = talia_native_client::places::files::LARGEST_FILE;
    assert!(44 + 2 * MOST_SAMPLES as u64 <= most);
}

#[test]
fn only_a_model_that_says_so_hears() {
    let config = json!({"providers": [
        {"instanceId": "one", "models": [
            {"slug": "deaf"},
            {"slug": "hears", "supportsAudioInput": true},
        ]},
        {"instanceId": "two", "models": [{"slug": "hears", "supportsAudioInput": false}]},
    ]});
    assert!(accepts_audio(&config, "one", "hears"));
    assert!(!accepts_audio(&config, "one", "deaf"));
    assert!(!accepts_audio(&config, "two", "hears"));
    assert!(!accepts_audio(&config, "three", "hears"));
    assert!(!accepts_audio(&json!({}), "one", "hears"));
}
