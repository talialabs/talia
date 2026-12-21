//! Every contract value of the answer key (`verifier/expected`) that the pinned
//! upstream accepts is read twice by the Rust types:
//!
//! - as upstream's decoder reads it, and then has to come out as upstream's
//!   codec writes it: unchanged, apart from what
//!   `tests/fixtures/answer-key.json` lists (mostly defaults that upstream's
//!   decoder fills in);
//! - `stored::as_written`, and then has to come out as the recorded text.
//!
//! `TALIA_ANSWER_KEY` and `TALIA_ANSWER_KEY_EXPECT` point it at another answer
//! key; write the second with
//! `node tools/contracts-export/expect.mjs <upstream> --answer-key <dir> --out <file>`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use talia_contracts::{
    OrchestrationV2Command, OrchestrationV2StoredEvent, OrchestrationV2ThreadProjection,
    OrchestrationV2ThreadShellSnapshot, stored,
};

fn path_from(variable: &str, default: &str) -> PathBuf {
    std::env::var_os(variable).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join(default),
        PathBuf::from,
    )
}

fn json_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("readable answer key directory") {
        let path = entry.expect("readable directory entry").path();
        if path.is_dir() {
            json_files(&path, out);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            out.push(path);
        }
    }
}

/// `(kind, JSON pointer)` of every contract value in one file.
fn values(document: &Value) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let empty = Vec::new();
    let no_keys = Map::new();
    let list = |pointer: &str| {
        document
            .pointer(pointer)
            .and_then(Value::as_array)
            .unwrap_or(&empty)
    };
    let keys = |pointer: &str| {
        document
            .pointer(pointer)
            .and_then(Value::as_object)
            .unwrap_or(&no_keys)
            .keys()
            .map(|key| format!("{pointer}/{}", key.replace('~', "~0").replace('/', "~1")))
            .collect::<Vec<_>>()
    };
    out.extend((0..list("/commands").len()).map(|i| ("command", format!("/commands/{i}"))));
    for (i, step) in list("/steps").iter().enumerate() {
        if step.get("command").is_some() {
            out.push(("command", format!("/steps/{i}/command")));
        }
    }
    out.extend(
        keys("/result/projections")
            .into_iter()
            .map(|p| ("projection", p)),
    );
    if document
        .pointer("/result/shellSnapshot")
        .is_some_and(|value| !value.is_null())
    {
        out.push(("shellSnapshot", "/result/shellSnapshot".to_owned()));
    }
    out.extend(
        keys("/result/capturedShellSnapshots")
            .into_iter()
            .map(|p| ("shellSnapshot", p)),
    );
    out.extend(
        (0..list("/result/storedEvents").len())
            .map(|i| ("storedEvent", format!("/result/storedEvents/{i}"))),
    );
    out
}

fn round_trip<T: DeserializeOwned + Serialize>(value: &Value) -> Result<String, String> {
    // From text, so that reading does what it does for bytes off the wire.
    let typed: T = serde_json::from_str(&value.to_string()).map_err(|error| error.to_string())?;
    serde_json::to_string(&typed).map_err(|error| error.to_string())
}

/// Where two values first differ, for a message a person can read.
fn difference(expected: &Value, got: &Value, at: &str) -> Option<String> {
    match (expected, got) {
        (Value::Object(expected), Value::Object(got)) => {
            for (key, value) in expected {
                let Some(other) = got.get(key) else {
                    return Some(format!("{at}/{key}: missing, upstream has {value}"));
                };
                if let Some(found) = difference(value, other, &format!("{at}/{key}")) {
                    return Some(found);
                }
            }
            if let Some(key) = got.keys().find(|key| !expected.contains_key(*key)) {
                return Some(format!("{at}/{key}: added"));
            }
            let order: Vec<&String> = expected.keys().collect();
            (order != got.keys().collect::<Vec<_>>()).then(|| {
                format!(
                    "{at}: key order {:?}, upstream {order:?}",
                    got.keys().collect::<Vec<_>>()
                )
            })
        }
        (Value::Array(expected), Value::Array(got)) if expected.len() == got.len() => expected
            .iter()
            .zip(got)
            .enumerate()
            .find_map(|(i, (a, b))| difference(a, b, &format!("{at}/{i}"))),
        _ => (expected != got).then(|| format!("{at}: {got}, upstream has {expected}")),
    }
}

#[test]
fn the_answer_key_survives_a_round_trip() {
    let dir = path_from("TALIA_ANSWER_KEY", "../../verifier/expected");
    let fixture = path_from("TALIA_ANSWER_KEY_EXPECT", "tests/fixtures/answer-key.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(fixture).unwrap()).unwrap();
    let place = |entry: &Value| {
        (
            entry["file"].as_str().unwrap().to_owned(),
            entry["pointer"].as_str().unwrap().to_owned(),
        )
    };
    let changed: HashMap<_, _> = fixture["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (place(e), e["value"].clone()))
        .collect();
    let rejected: HashMap<_, _> = fixture["rejected"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (place(e), e["reason"].clone()))
        .collect();

    let mut files = Vec::new();
    json_files(&dir, &mut files);
    files.sort();
    let mut counts = BTreeMap::<&str, u64>::new();
    let mut failures = Vec::new();
    let read = |kind: &str, input: &Value| match kind {
        "command" => round_trip::<OrchestrationV2Command>(input),
        "projection" => round_trip::<OrchestrationV2ThreadProjection>(input),
        "shellSnapshot" => round_trip::<OrchestrationV2ThreadShellSnapshot>(input),
        _ => round_trip::<OrchestrationV2StoredEvent>(input),
    };
    let compare = |place: &str, expected: &Value, got: Result<String, String>| match got {
        Ok(got) if got == expected.to_string() => None,
        Ok(got) => {
            let got: Value = serde_json::from_str(&got).unwrap();
            let found =
                difference(expected, &got, "").unwrap_or_else(|| "number spelling".to_owned());
            Some(format!("{place}: {found}"))
        }
        Err(error) => Some(format!("{place}: does not read: {error}")),
    };
    for file in files {
        let document: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let name = file
            .strip_prefix(&dir)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        for (kind, pointer) in values(&document) {
            let input = document.pointer(&pointer).unwrap();
            let key = (name.clone(), pointer.clone());
            *counts.entry(kind).or_default() += 1;
            let got = read(kind, input);
            if rejected.contains_key(&key) {
                if got.is_ok() {
                    failures.push(format!(
                        "{name}{pointer}: upstream refuses it, talia reads it"
                    ));
                }
                continue;
            }
            let expected = changed.get(&key).unwrap_or(input);
            failures.extend(compare(&format!("{name}{pointer}"), expected, got));
            let kept = stored::as_written(|| read(kind, input));
            failures.extend(compare(
                &format!("{name}{pointer} as written"),
                input,
                kept,
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} values differ:\n{}",
        failures.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    let recorded: BTreeMap<&str, u64> = fixture["counts"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_u64().unwrap()))
        .collect();
    assert_eq!(counts, recorded);
}
