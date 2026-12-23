//! What Codex is given to hear: compared with what upstream's `CodexAudio.ts`
//! says of the same files (`tests/fixtures/audio.json`, written by
//! `tests/oracle/audio.mjs`), and the limits with the cases of upstream's
//! `CodexAdapter.test.ts`.

use std::fs::File;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::audio::{Clips, measured};

fn bytes(case: &Value) -> Vec<u8> {
    let mut bytes = Vec::new();
    for part in case["parts"].as_array().unwrap() {
        match part.as_str() {
            Some(hex) => bytes.extend((0..hex.len()).step_by(2).map(|at| byte(&hex[at..at + 2]))),
            None => {
                let zeros = usize::try_from(part.as_u64().unwrap()).unwrap();
                bytes.resize(bytes.len() + zeros, 0);
            }
        }
    }
    bytes
}

fn byte(hex: &str) -> u8 {
    u8::from_str_radix(hex, 16).unwrap()
}

#[test]
fn a_file_is_judged_and_measured_as_upstream_does_it() {
    let dir = tempfile::tempdir().unwrap();
    let cases: Value = serde_json::from_str(include_str!("../tests/fixtures/audio.json")).unwrap();
    let cases = cases.as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let extension = case["extension"].as_str().unwrap();
        let path = dir.path().join(format!("case.{extension}"));
        std::fs::write(&path, bytes(case)).unwrap();
        // With all of the budget left, so the file is read for its length.
        let heard = measured(&path, extension, u64::MAX);
        let name = format!("{extension} {}", case["name"]);
        assert_eq!(heard.is_some(), case["audio"] == true, "{name}");
        if let Some((_, decoded)) = heard {
            assert_eq!(decoded, case["decoded"].as_u64().unwrap(), "{name}");
        }
    }
}

/// A WAV of `size` bytes, mono PCM16 at `rate`, most of it a hole.
fn wav(dir: &Path, name: &str, rate: u32, size: u64) -> PathBuf {
    let mut header = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    header.extend(16_u32.to_le_bytes());
    header.extend(0x0001_0001_u32.to_le_bytes());
    header.extend(rate.to_le_bytes());
    header.extend((rate * 2).to_le_bytes());
    header.extend(0x0010_0002_u32.to_le_bytes());
    header.extend(b"data\0\0\0\0");
    let length = |less: u64| u32::try_from(size - less).unwrap().to_le_bytes();
    header[4..8].copy_from_slice(&length(8));
    header[40..44].copy_from_slice(&length(44));
    let path = dir.join(name);
    std::fs::write(&path, header).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(size)
        .unwrap();
    path
}

/// The files of one message that are sent: none when they do not all fit.
fn sent(paths: &[PathBuf]) -> Vec<&PathBuf> {
    let mut clips = Clips::default();
    let taken: Vec<_> = paths.iter().filter(|path| clips.take(path)).collect();
    if clips.fit() { taken } else { Vec::new() }
}

#[test]
fn a_file_over_the_data_url_limit_keeps_all_audio_back() {
    let dir = tempfile::tempdir().unwrap();
    // The largest WAV whose data URL fits, and the next one.
    let largest = wav(dir.path(), "largest.wav", 24_000, 39_321_582);
    let small = wav(dir.path(), "small.wav", 24_000, 1000);
    let both = [small.clone(), largest.clone()];
    assert_eq!(sent(&both), [&small, &largest]);
    let over = wav(dir.path(), "over.wav", 24_000, 39_321_584);
    assert!(sent(&[small, over]).is_empty());
}

#[test]
fn a_message_is_held_to_the_budgets_as_a_whole() {
    let dir = tempfile::tempdir().unwrap();
    // Each fits; together they are over 50 MiB on disk.
    let half = |name| wav(dir.path(), name, 48_000, 27 * 1024 * 1024);
    assert_eq!(sent(&[half("a.wav")]).len(), 1);
    assert!(sent(&[half("b.wav"), half("c.wav")]).is_empty());
    // 16 kHz decodes to half as much again: five fit on disk and not decoded.
    let five = |name: usize| {
        let name = format!("{name}.wav");
        wav(dir.path(), &name, 16_000, 288 * 32_000 + 44)
    };
    let clips: Vec<_> = (0..5).map(five).collect();
    assert_eq!(sent(&clips[..4]).len(), 4);
    assert!(sent(&clips).is_empty());
}

#[test]
fn a_file_that_is_not_there_or_not_audio_is_passed_over() {
    let dir = tempfile::tempdir().unwrap();
    let good = wav(dir.path(), "good.wav", 24_000, 1000);
    let gone = dir.path().join("gone.wav");
    let text = dir.path().join("text.wav");
    std::fs::write(&text, "not a recording, whatever it is called").unwrap();
    let folder = dir.path().join("folder.wav");
    std::fs::create_dir(&folder).unwrap();
    let unheard = dir.path().join("song.flac");
    std::fs::copy(&good, &unheard).unwrap();
    let all = [gone, text, folder, unheard, good.clone()];
    assert_eq!(sent(&all), [&good]);
}
