//! The live output of a command, compared with `tests/fixtures/tail.json`.

use base64::Engine;
use serde_json::{Value, json};
use talia_claude::tail::{Tail, root};
use talia_claude_cli::Env;

fn fixture() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tail.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// As `short` of `tail.mjs`.
fn short(chunk: &str) -> Value {
    let units: Vec<u16> = chunk.encode_utf16().collect();
    if units.len() <= 100 {
        return json!(chunk);
    }
    let text = |units: &[u16]| String::from_utf16(units).unwrap();
    json!({
        "length": units.len(),
        "start": text(&units[..20]),
        "end": text(&units[units.len() - 20..]),
    })
}

#[test]
fn output_as_upstream() {
    use std::io::Write;
    for case in fixture()["tails"].as_array().unwrap() {
        let dir = tempfile::tempdir().unwrap();
        let mut tail = Tail::new(dir.path().to_owned(), "session-1", "task-1");
        for (at, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let session = step["session"].as_str().unwrap_or("session-1");
            let folder = dir.path().join("-work").join(session).join("tasks");
            let file = folder.join("task-1.output");
            if step["remove"] == true {
                std::fs::remove_file(&file).unwrap();
            }
            if let Some(bytes) = step["add"].as_str() {
                std::fs::create_dir_all(&folder).unwrap();
                let bytes = base64::prelude::BASE64_STANDARD.decode(bytes).unwrap();
                let count = step["repeat"].as_u64().unwrap_or(1);
                let mut open = std::fs::OpenOptions::new();
                let again = step["replace"] == true;
                open.create(true).append(!again).write(true).truncate(again);
                let mut file = open.open(&file).unwrap();
                file.write_all(&bytes.repeat(count as usize)).unwrap();
            }
            let chunks: Vec<String> = if step["stop"] == true {
                tail.finish()
            } else {
                tail.poll().into_iter().collect()
            };
            let chunks: Vec<Value> = chunks.iter().map(|chunk| short(chunk)).collect();
            assert_eq!(json!(chunks), step["chunks"], "{} step {at}", case["name"]);
        }
        assert!(tail.is_over());
    }
}

#[test]
fn stops_looking_for_a_file_that_never_comes() {
    let dir = tempfile::tempdir().unwrap();
    let mut tail = Tail::new(dir.path().to_owned(), "session-1", "task-1");
    let looks = std::iter::from_fn(|| (!tail.is_over()).then(|| tail.poll()));
    assert_eq!(looks.count(), 40);
}

#[test]
fn folder_as_upstream() {
    for case in fixture()["roots"].as_array().unwrap() {
        let env = case["env"].as_object().unwrap().iter();
        let env: Env = env
            .map(|(name, value)| (name.into(), value.as_str().unwrap().into()))
            .collect();
        for (mac, platform) in [(false, "linux"), (true, "darwin")] {
            let found = root(&env, case["cwd"].as_str(), mac).display().to_string();
            let (folder, uid) = found.rsplit_once('-').unwrap();
            assert!(uid.parse::<u32>().is_ok());
            assert_eq!(json!(format!("{folder}-<uid>")), case[platform], "{case}");
        }
    }
}
