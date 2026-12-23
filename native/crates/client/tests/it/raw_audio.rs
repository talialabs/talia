//! "Raw audio": the file of a recording, and which models are said to hear it.

use serde_json::{Value, json};
use talia_native_client::raw_audio::{MOST_SAMPLES, accepts_audio, is_recording, name, wav};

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
