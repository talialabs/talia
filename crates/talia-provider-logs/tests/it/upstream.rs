//! What upstream's code answered to the same records
//! (`tests/oracle/logs.mjs`).

use std::collections::BTreeMap;
use std::fs::{self, File, FileTimes};
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_provider_logs::{
    CodexThreads, Limits, Stream, bound, redact, should_persist, thread_log_path,
};

use crate::support::{Logs, NOW, untimed};

fn recorded(part: &str) -> Vec<Value> {
    let all: Value = serde_json::from_str(include_str!("../upstream/logs.json")).unwrap();
    let part = all[part].as_array().unwrap().clone();
    assert!(!part.is_empty());
    part
}

/// The recipes of the script, made into what they stand for.
fn expand(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.iter().map(expand).collect(),
        Value::Object(map) => {
            let count = |value: &Value| usize::try_from(value.as_u64().unwrap()).unwrap();
            if let Some(recipe) = map.get("$text") {
                let unit = recipe[0].as_str().unwrap();
                return unit.repeat(count(&recipe[1])).into();
            }
            if let Some(recipe) = map.get("$list") {
                return vec![expand(&recipe[1]); count(&recipe[0])].into();
            }
            if let Some(keys) = map.get("$keys") {
                let all = (0..count(keys)).map(|index| (format!("k{index}"), index.into()));
                return Value::Object(all.collect::<Map<_, _>>());
            }
            if let Some(levels) = map.get("$deep") {
                return (0..count(levels))
                    .fold("bottom".into(), |nested, _| json!({ "event": nested }));
            }
            let all = map
                .iter()
                .map(|(key, nested)| (key.clone(), expand(nested)));
            Value::Object(all.collect())
        }
        _ => value.clone(),
    }
}

/// A long answer is recorded as its digest.
fn short(answer: &str) -> Value {
    let length = answer.encode_utf16().count();
    if length <= 2000 {
        return answer.into();
    }
    let digest: String = Sha256::digest(answer.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    json!({ "length": length, "sha256": digest })
}

fn stream(name: &Value) -> Stream {
    match name.as_str().unwrap() {
        "native" => Stream::Native,
        "canonical" => Stream::Canonical,
        "orchestration" => Stream::Orchestration,
        other => panic!("{other}"),
    }
}

#[test]
fn the_same_records_are_kept() {
    for case in recorded("persisted") {
        let kept = should_persist(stream(&case["stream"]), &case["event"]);
        assert_eq!(kept, case["kept"].as_bool().unwrap(), "{case}");
    }
}

#[test]
fn a_record_is_cut_as_upstream_cuts_it() {
    for case in recorded("bounded") {
        let event = expand(&case["event"]);
        let answer = talia_json::stringify(&bound(&event));
        assert_eq!(short(&answer), case["bounded"], "{}", case["event"]);
    }
}

#[test]
fn secrets_are_taken_out_of_codexs_records_as_upstream_does() {
    for case in recorded("redacted") {
        let event = json!({
            "direction": "outgoing",
            "stage": "decoded",
            "payload": expand(&case["payload"]),
        });
        let record = json!({
            "provider": "codex",
            "protocol": "codex.app-server",
            "kind": "protocol",
            "providerSessionId": "session-1",
            "event": redact(&bound(&event)),
        });
        let answer = talia_json::stringify(&record);
        assert_eq!(short(&answer), case["record"], "{}", case["payload"]);
    }
}

#[test]
fn the_files_have_upstreams_names() {
    for case in recorded("threads") {
        let thread = case["thread"].as_str().unwrap();
        let path = thread_log_path(Path::new("/logs/provider/events.log"), thread);
        let name = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(name, case["file"].as_str().unwrap(), "{thread:?}");
    }
}

#[test]
fn codexs_frames_go_to_upstreams_threads() {
    let mut threads = CodexThreads::default();
    for case in recorded("routed") {
        let outgoing = case["direction"] == "outgoing";
        let thread = threads.route(outgoing, &case["frame"]);
        assert_eq!(json!(thread), case["thread"], "{case}");
    }
}

#[tokio::test]
async fn the_lines_and_files_are_upstreams() {
    for case in recorded("lines") {
        let logs = Logs::new();
        let mut limits = Limits::default();
        if let Some(bytes) = case["options"]["maxBytes"].as_u64() {
            limits.max_bytes = bytes;
        }
        if let Some(files) = case["options"]["maxFiles"].as_u64() {
            limits.max_files = u32::try_from(files).unwrap();
        }
        let store = logs.open(limits).await;
        for record in case["records"].as_array().unwrap() {
            store.write(stream(&record[0]), record[1].as_str(), &expand(&record[2]));
        }
        store.close().await;
        let files: BTreeMap<String, Value> = untimed(logs.folder.path())
            .into_iter()
            .map(|(name, content)| (name, short(&content)))
            .collect();
        assert_eq!(serde_json::to_value(files).unwrap(), case["files"]);
    }
}

#[tokio::test]
async fn what_is_old_or_too_much_is_removed_as_upstream_does() {
    const MB: u64 = 1024 * 1024;
    const DAY: u64 = 24 * 60 * 60 * 1000;
    let header = "[2026-01-01T00:00:00.000Z] NTIVE: {}\n";
    for case in recorded("retention") {
        let logs = Logs::new();
        for file in case["files"].as_array().unwrap() {
            let name = file[0].as_str().unwrap();
            let age = file[1].as_u64().unwrap() * DAY;
            let size = file[2].as_u64().unwrap() * MB;
            let mut made = File::create(logs.folder.path().join(name)).unwrap();
            made.write_all(file[3].as_str().unwrap_or(header).as_bytes())
                .unwrap();
            // Sparse: it takes no room.
            if size > 0 {
                made.set_len(size).unwrap();
            }
            let then = u64::try_from(NOW).unwrap() - age;
            let then = UNIX_EPOCH + Duration::from_millis(then);
            made.set_times(FileTimes::new().set_modified(then)).unwrap();
        }
        let store = logs.open(Limits::default()).await;
        store.close().await;
        let mut kept: Vec<String> = fs::read_dir(logs.folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        kept.sort();
        assert_eq!(json!(kept), case["kept"], "{}", case["files"]);
    }
}
